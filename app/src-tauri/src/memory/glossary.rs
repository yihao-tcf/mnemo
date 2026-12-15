//! 中英术语扩展（08 第七节第 2 项第 7 条）：内置一份技术术语对照表，查询词命中时加上同义词，
//! 作为一路（权重 0.5）加入记忆检索的融合；覆盖率也认同义词。用户可以在 设置 → 索引 里加（每行一组，用 | 分隔）。
//!
//! 只收两个字以上的中文词（单字「包」「锁」会误中「包括」「锁定」）和不会到处出现的英文词。

use std::collections::HashSet;
use std::sync::LazyLock;

/// 内置对照表：每行一组，第一个是中文，其余是英文写法
const BUILTIN: &str = "钩子|hook|hooks
记忆|memory|memories
记忆库|memory store|memory bank
整理|dreaming|consolidate|consolidation
向量|embedding|embeddings|vector|vectors
向量检索|semantic search|vector search
检索|search|retrieval
召回|recall
重排|rerank|reranking
排序|ranking|sort
索引|index|indexing
全文检索|full-text search|fts
分词|tokenize|tokenizer|tokenization
关键词|keyword|keywords
相似度|similarity
余弦|cosine
提示词|prompt|prompts
上下文|context
上下文窗口|context window
模型|model|llm
大模型|llm|large language model
推理|inference|reasoning
微调|fine-tune|fine-tuning
智能体|agent|agents
工具调用|tool call|tool use|function calling
技能|skill|skills
插件|plugin|plugins
扩展|extension|extensions
命令行|cli|command line
终端|terminal
会话|session|sessions
对话|chat|conversation
历史会话|session history|chat history
每日笔记|daily note|daily notes
笔记|note|notes
知识库|knowledge base
问题页|question page|wiki page
观察|observation|observations
依据|evidence
可信度|trust|confidence
核验|verify|verification
过期|stale|outdated|expired
取代|supersede|superseded
归档|archive|archived
遗忘|forget|forgetting
衰减|decay
半衰期|half-life
回滚|rollback|revert
回放|replay
快照|snapshot
备份|backup
恢复|restore|recover
同步|sync|synchronize
增量|incremental
迁移|migration|migrate
数据库|database
表结构|schema
字段|field|column
主键|primary key
外键|foreign key
事务|transaction
查询|query
连接池|connection pool
缓存|cache|caching
队列|queue
消息队列|message queue
互斥锁|mutex|lock
死锁|deadlock
并发|concurrency|concurrent
线程|thread|threads
进程|process
协程|coroutine
异步|async|asynchronous
回调|callback
事件|event|events
监听|listener|watcher
订阅|subscribe|subscription
发布|publish|release
部署|deploy|deployment
构建|build
编译|compile|compiler
打包|bundle|packaging
依赖|dependency|dependencies
版本|version
升级|upgrade
降级|downgrade
补丁|patch
分支|branch
合并|merge
提交|commit
拉取请求|pull request
代码审查|code review
测试|test|testing
单元测试|unit test
集成测试|integration test
端到端|e2e|end-to-end
断言|assert|assertion
覆盖率|coverage
基准测试|benchmark
性能|performance|perf
延迟|latency
吞吐|throughput
内存|ram
内存泄漏|memory leak
崩溃|crash
报错|error|errors
异常|exception
警告|warning
日志|log|logs|logging
调试|debug|debugging
断点|breakpoint
堆栈|stack trace|stacktrace
超时|timeout
重试|retry
限流|rate limit|throttle
熔断|circuit breaker
权限|permission|permissions
认证|authentication|auth
授权|authorization|authorize
密钥|secret|api key
加密|encrypt|encryption
解密|decrypt|decryption
签名|signature
证书|certificate|cert
代理|proxy
网关|gateway
接口|api|interface
端点|endpoint
路由|route|routing|router
请求|request
响应|response
状态码|status code
跨域|cors
前端|frontend|front-end
后端|backend|back-end
界面|ui
组件|component|components
样式|style|css
布局|layout
主题|theme
深色模式|dark mode
国际化|i18n|internationalization
本地化|localization|l10n
状态管理|state management
渲染|render|rendering
弹窗|modal|dialog|popup
按钮|button
表单|form
输入框|input box
下拉框|dropdown
菜单|menu
导航|navigation
侧边栏|sidebar
标签页|tab|tabs
表格|table
图表|chart
配置|config|configuration
设置|settings|preferences
环境变量|env var|environment variable
配置文件|config file
参数|parameter|argument|param
开关|toggle|switch
功能开关|feature flag
默认值|default value
模板|template
脚本|script
正则|regex|regular expression
解析|parse|parser
序列化|serialize|serialization
反序列化|deserialize|deserialization
格式化|format|formatter
校验|validate|validation
泛型|generic|generics
结构体|struct
枚举|enum
特征|trait
闭包|closure
模块|module
依赖包|crate|package
框架|framework
运行时|runtime
容器|container|docker
镜像|image
集群|cluster
微服务|microservice
负载均衡|load balancer|load balancing
监控|monitor|monitoring
告警|alert|alerting
指标|metric|metrics
追踪|tracing
链路|trace
埋点|telemetry
定时任务|cron|scheduled task|scheduler
后台任务|background job|background task
守护进程|daemon
目录|directory|folder
路径|path
符号链接|symlink
压缩|compress|compression
解压|decompress|unzip
上传|upload
下载|download
导入|import
导出|export
去重|dedupe|dedup|deduplicate
冲突|conflict
重复|duplicate
差异|diff
补全|completion|autocomplete
提议|proposal
审批|approve|approval
用户偏好|user preference
偏好|preference|preferences
习惯|habit
踩坑|pitfall|gotcha
方案|solution|approach
决定|decision
路线图|roadmap
需求|requirement|requirements
文档|doc|docs|documentation
注释|comment|comments
规范|convention|guideline
架构|architecture
设计|design
重构|refactor|refactoring
优化|optimize|optimization
清理|cleanup
删除|delete|remove
更新|update
修复|fix|bugfix
回归|regression
兼容|compatibility|compatible
跨平台|cross-platform
桌面端|desktop
移动端|mobile
浏览器|browser
服务器|server
客户端|client
远程|remote
云端|cloud
沙箱|sandbox
虚拟机|virtual machine
工作区|workspace
项目|project
仓库|repository|repo
实体|entity|entities
知识图谱|knowledge graph
时间线|timeline
时间戳|timestamp
周报|weekly report
报告|report
摘要|summary
总结|recap
标签|tag|tags|label";

/// 同义词最多加几个（查询很长时不要扩出一大串）
const MAX_ADD: usize = 12;

fn parse_line(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in line.split(['|', '=', ',', '，', '、', '↔', ';', '；']) {
        let w = w.trim().to_lowercase();
        if w.chars().count() >= 2 && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

static GROUPS: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| BUILTIN.lines().map(parse_line).filter(|g| g.len() >= 2).collect());

/// 内置组数（界面显示用）
pub fn builtin_count() -> usize {
    GROUPS.len()
}

/// 词是不是出现在（已转小写的）查询里：中文按子串；英文要整词（前后不是字母数字）
fn present(lower: &str, w: &str) -> bool {
    if !w.is_ascii() {
        return lower.contains(w);
    }
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(i) = lower[from..].find(w) {
        let s = from + i;
        let e = s + w.len();
        let before = s == 0 || !bytes[s - 1].is_ascii_alphanumeric();
        let after = e >= bytes.len() || !bytes[e].is_ascii_alphanumeric();
        if before && after {
            return true;
        }
        from = s + 1;
    }
    false
}

/// 查询命中的组：返回要加的同义词（查询里已有的不加）
pub fn expand(query: &str, extra: &[String]) -> Vec<String> {
    let lower = query.to_lowercase();
    let user: Vec<Vec<String>> = extra.iter().map(|l| parse_line(l)).filter(|g| g.len() >= 2).collect();
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for g in user.iter().chain(GROUPS.iter()) {
        if !g.iter().any(|w| present(&lower, w)) {
            continue;
        }
        for w in g {
            if !present(&lower, w) && seen.insert(w.clone()) {
                out.push(w.clone());
            }
        }
        if out.len() >= MAX_ADD {
            break;
        }
    }
    out.truncate(MAX_ADD);
    out
}

/// 一组查询词各自的同义词（覆盖率用：记忆里出现词本身或任一同义词都算覆盖）
pub fn synonyms_of(term: &str, extra: &[String]) -> Vec<String> {
    let t = term.to_lowercase();
    let user: Vec<Vec<String>> = extra.iter().map(|l| parse_line(l)).filter(|g| g.len() >= 2).collect();
    let mut out: Vec<String> = Vec::new();
    for g in user.iter().chain(GROUPS.iter()) {
        if g.contains(&t) {
            for w in g {
                if *w != t && !out.contains(w) {
                    out.push(w.clone());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_both_ways_and_respects_words() {
        assert!(builtin_count() >= 200, "{}", builtin_count());
        let e = expand("钩子怎么装", &[]);
        assert!(e.contains(&"hook".to_string()), "{e:?}");
        let e = expand("how to install the hook", &[]);
        assert!(e.contains(&"钩子".to_string()), "{e:?}");
        // 「hooks」不在查询里也会加；查询里已有的不加
        assert!(!expand("hook 钩子", &[]).contains(&"hook".to_string()));
        // 英文要整词：「webhook」不命中「hook」
        assert!(!expand("webhook config", &[]).contains(&"钩子".to_string()));
        // 用户加的组优先
        let e = expand("智忆的接力", &["接力|handoff|relay".into()]);
        assert_eq!(e.first().map(String::as_str), Some("handoff"), "{e:?}");
        assert!(synonyms_of("Dreaming", &[]).contains(&"整理".to_string()));
        // 没有对照的不加
        assert!(expand("土豆炖牛肉", &[]).is_empty());
    }
}
