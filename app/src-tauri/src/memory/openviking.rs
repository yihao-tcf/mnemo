use reqwest::{header::HeaderValue, Client, RequestBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Deserialize, serde::Serialize)]
pub(super) struct Config {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    managed: bool,
    #[serde(default)]
    account: String,
    #[serde(default)]
    user: String,
    url: String,
    api_key: String,
}

fn entry(ns: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new("mnemo-openviking", ns).map_err(|_| "系统凭据库不可用".into())
}

impl Config {
    fn api(&self) -> Result<String, String> {
        let url = reqwest::Url::parse(self.url.trim()).map_err(|_| "服务地址无效")?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(url.scheme() == "https" || (!self.managed && local && url.scheme() == "http"))
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || self.api_key.trim().is_empty()
        {
            return Err("请填写用户 API Key 和 HTTPS 服务地址，仅本机开源服务允许 HTTP，地址不得含凭据、查询或片段".into());
        }
        Ok(format!("{}/api/v1", url.as_str().trim_end_matches('/')))
    }
    pub fn public(&self) -> Result<Value, String> {
        let api = self.api()?;
        Ok(
            json!({"name":self.name.trim(),"managed":self.managed,"account":self.account.trim(),"user":self.user.trim(),"url":api.trim_end_matches("/api/v1")}),
        )
    }
    pub fn save(&self, ns: &str) -> Result<(), String> {
        let data = serde_json::to_string(self).map_err(|e| e.to_string())?;
        entry(ns)?
            .set_password(&data)
            .map_err(|_| "无法保存到系统凭据库".into())
    }
}

pub(super) struct Viking {
    api: String,
    http: Client,
    pub(super) root: String,
}

impl Viking {
    pub async fn connect(namespace: &str) -> Result<Self, String> {
        if namespace.is_empty()
            || !namespace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("OpenViking 数据目录无效".into());
        }
        if namespace.starts_with("profile-") {
            let data = entry(namespace)?
                .get_password()
                .map_err(|_| "请重新保存 OpenViking 凭据")?;
            let cfg = serde_json::from_str(&data).map_err(|_| "OpenViking 凭据无效")?;
            return Self::with_config(namespace, &cfg).await;
        }
        let path = dirs::home_dir()
            .ok_or("无法定位用户目录")?
            .join(".openviking")
            .join("ovcli.conf");
        let data = tokio::fs::read(path)
            .await
            .map_err(|_| "无法读取 ~/.openviking/ovcli.conf")?;
        let cfg: Config = serde_json::from_slice(&data).map_err(|_| "OpenViking 配置格式错误")?;
        if !matches!(
            cfg.url.trim_end_matches('/'),
            "http://localhost:1933" | "http://127.0.0.1:1933"
        ) || cfg.api_key.trim().is_empty()
        {
            return Err("需配置本机 OpenViking 1933 端口和 API Key".into());
        }
        Self::with_config(namespace, &cfg).await
    }

    pub async fn with_config(namespace: &str, cfg: &Config) -> Result<Self, String> {
        let api = cfg.api()?;
        let secret = if cfg.managed {
            format!("Bearer {}", cfg.api_key.trim())
        } else {
            cfg.api_key.trim().to_owned()
        };
        let mut key = HeaderValue::from_str(&secret).map_err(|_| "无效的 API Key")?;
        key.set_sensitive(true);
        let mut headers = reqwest::header::HeaderMap::new();
        if cfg.managed {
            headers.insert("authorization", key);
        } else {
            headers.insert("x-api-key", key);
            for (name, value) in [
                ("x-openviking-account", &cfg.account),
                ("x-openviking-user", &cfg.user),
            ] {
                if !value.trim().is_empty() {
                    headers.insert(
                        name,
                        HeaderValue::from_str(value.trim()).map_err(|_| "账号或用户 ID 无效")?,
                    );
                }
            }
        }
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(35))
            .build()
            .map_err(|e| e.to_string())?;
        let user = request(
            http.get(format!("{api}/fs/stat"))
                .timeout(Duration::from_secs(2))
                .query(&[("uri", "viking://~")]),
        )
        .await?;
        let home = user["uri"]
            .as_str()
            .filter(|s| s.starts_with("viking://user/"))
            .ok_or("无法确认 OpenViking 用户")?;
        Ok(Self {
            http,
            api,
            root: format!("{home}/resources/mnemo-{namespace}"),
        })
    }

    fn uri(&self, id: &str) -> Result<String, String> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err("无效的文档标识".into());
        }
        Ok(format!("{}/{id}.md", self.root))
    }

    pub async fn read(&self, id: &str) -> Result<Option<String>, String> {
        match request(
            self.http
                .get(format!("{}/content/read", self.api))
                .query(&[("uri", self.uri(id)?)]),
        )
        .await
        {
            Ok(Value::String(text)) => Ok(Some(text)),
            Err(e) if e == "NOT_FOUND" => Ok(None),
            Err(e) => Err(e),
            _ => Err("OpenViking 未返回正文".into()),
        }
    }

    pub async fn write(&self, id: &str, text: &str, create: bool) -> Result<(), String> {
        let body = json!({"uri":self.uri(id)?,"content":text,"mode":if create {"create"} else {"replace"},"wait":true,"timeout":30});
        let result = request(
            self.http
                .post(format!("{}/content/write", self.api))
                .json(&body),
        )
        .await?;
        if result["vector_status"] != "complete" || result["semantic_status"] != "complete" {
            return Err("OpenViking 索引尚未完成".into());
        }
        Ok(())
    }

    pub async fn remove(&self, id: &str) -> Result<(), String> {
        request(
            self.http
                .delete(format!("{}/fs", self.api))
                .query(&[("uri", self.uri(id)?)]),
        )
        .await
        .map(|_| ())
    }

    pub async fn find(&self, query: &str, min_score: Option<f64>) -> Result<Vec<String>, String> {
        let body = json!({"query":query,"target_uri":self.root,"limit":30});
        let result = request(
            self.http
                .post(format!("{}/search/find", self.api))
                .timeout(Duration::from_secs(5))
                .json(&body),
        )
        .await?;
        let prefix = format!("{}/", self.root);
        Ok(result["resources"]
            .as_array()
            .ok_or("OpenViking 检索响应无效")?
            .iter()
            .filter(|v| min_score.is_none_or(|min| v["score"].as_f64().is_some_and(|s| s >= min)))
            .filter_map(|v| {
                v["uri"]
                    .as_str()?
                    .strip_prefix(&prefix)?
                    .strip_suffix(".md")
            })
            .filter(|id| self.uri(id).is_ok())
            .map(str::to_owned)
            .collect())
    }
}

async fn request(req: RequestBuilder) -> Result<Value, String> {
    let response = req.send().await.map_err(|e| e.without_url().to_string())?;
    let status = response.status();
    let data: Value = response
        .json()
        .await
        .map_err(|_| format!("OpenViking HTTP {status}"))?;
    if !status.is_success() || data["status"] != "ok" {
        return Err(data["error"]["code"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("OpenViking HTTP {status}")));
    }
    Ok(data["result"].clone())
}

#[tokio::test]
#[ignore = "requires local OpenViking with indexing enabled"]
async fn live_document_lifecycle() {
    let namespace = format!("test-{}", uuid::Uuid::new_v4());
    let client = Viking::connect(&namespace).await.unwrap();
    assert!(client.uri("../escape").is_err());
    client
        .write(
            "memory",
            "The cobalt lighthouse runs on solar batteries.",
            true,
        )
        .await
        .unwrap();
    let reopened = Viking::connect(&namespace).await.unwrap();
    let hits = reopened.find("solar lighthouse", None).await.unwrap();
    let updated = "The cobalt lighthouse now uses tidal turbines.";
    reopened.write("memory", updated, false).await.unwrap();
    let read = client.read("memory").await.unwrap();
    client.remove("memory").await.unwrap();
    assert_eq!(client.read("memory").await.unwrap(), None);
    assert_eq!(read.as_deref(), Some(updated));
    assert!(hits.iter().any(|id| id == "memory"));
}

#[test]
fn deployment_boundaries() {
    let mut cfg = Config {
        name: "demo".into(),
        url: "https://example.org/proxy/".into(),
        api_key: "private".into(),
        managed: false,
        user: "default".into(),
        account: "default".into(),
    };
    assert_eq!(cfg.api().unwrap(), "https://example.org/proxy/api/v1");
    assert!(!cfg.public().unwrap().to_string().contains("private"));
    for url in [
        "http://example.org",
        "https://user:pass@example.org",
        "https://example.org/?key=value",
        "file:///tmp/a",
    ] {
        cfg.url = url.into();
        assert!(cfg.api().is_err());
    }
    cfg.url = "http://localhost:1933".into();
    assert!(cfg.api().is_ok());
    cfg.managed = true;
    assert!(cfg.api().is_err());
}
