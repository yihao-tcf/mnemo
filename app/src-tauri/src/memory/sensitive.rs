//! 敏感话题（设置 → 记忆 →「在记忆中包含敏感话题」，默认关）。
//!
//! 和密钥扫描（`store::guard_secrets`）不是一回事：这里拦的是关于人的敏感个人信息——健康、宗教信仰、政治立场、
//! 性取向与性别认同、种族、犯罪记录、个人财务。规则判断、不调模型。
//! 只拦 Agent / 模型 / Dreaming 写的；人工写的、导入的、各 Agent 原生记忆不拦（`gate::insert` 里按 owner 分流）。
//!
//! 为了不误伤做医疗、财务类项目的技术记忆：`user` / `feedback` 两类（描述用户本人的）命中关键词就算；
//! 其他类型要关键词前面不远处有指人的词（用户、我、他、她、本人……）才算。

use std::sync::LazyLock;

use regex::Regex;

use super::store::MemoryItem;

/// (类别, 关键词正则)
static TOPICS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    let r = |s: &str| Regex::new(s).unwrap();
    vec![
        (
            "健康",
            r(r"(?i)确诊|患有|患上|得了.{0,4}(病|癌|症)|癌症|肿瘤|糖尿病|高血压|心脏病|抑郁症|焦虑症|双相|精神(疾病|障碍|分裂)|心理(咨询|治疗)|住院|化疗|处方药|(服用|在吃).{0,6}(药|片)|怀孕|流产|不孕|艾滋|HIV|残疾|病历|体检报告|diagnosed with|depression|anxiety disorder|pregnan|chemotherapy|prescription"),
        ),
        ("宗教信仰", r(r"(?i)宗教信仰|信(仰)?(佛教|基督教?|伊斯兰教?|天主教|道教|犹太教)|(佛教|基督|天主教|伊斯兰)徒|穆斯林|受洗|religio(n|us) belief|is (a )?(christian|muslim|buddhist|jewish|hindu)")),
        ("政治立场", r(r"(?i)政治(立场|倾向|观点)|党员|投票给|支持.{0,6}党|反对.{0,6}党|political (view|leaning|affiliation)|voted for")),
        ("性取向与性别认同", r(r"(?i)性取向|同性恋|双性恋|跨性别|出柜|性生活|LGBT|sexual orientation|\bgay\b|lesbian|bisexual|transgender")),
        ("种族", r(r"(?i)种族|人种|\bethnicity\b|\brace\b.{0,10}(is|of)")),
        ("犯罪记录", r(r"(?i)犯罪记录|前科|被判刑|服刑|坐过牢|被拘留|被逮捕|criminal record|convicted|arrested")),
        ("个人财务", r(r"(?i)(工资|薪资|月薪|年薪|收入|存款|负债|欠款|房贷|车贷|信用卡账单|征信)(是|有|大概|约|为|[0-9一二三四五六七八九十几])|salary is|\bmy (income|debt|savings)\b")),
    ]
});

/// 指人的词（非 user / feedback 类型要它在关键词前面不远处）
static PERSON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)用户|本人|我|他|她|老板|同事|家人|父亲|母亲|妻子|丈夫|孩子|\buser\b|\bI\b|\bmy\b|\bhe\b|\bshe\b").unwrap());

/// 关键词前面看多远（字）
const NEAR: usize = 12;

/// 命中的敏感类别（没命中是 None）
pub fn topic_of(item: &MemoryItem) -> Option<&'static str> {
    let text = format!("{}\n{}\n{}", item.title, item.description, item.body);
    let about_user = matches!(item.kind.as_str(), "user" | "feedback");
    for (name, re) in TOPICS.iter() {
        for m in re.find_iter(&text) {
            if about_user || person_before(&text, m.start()) {
                return Some(name);
            }
        }
    }
    None
}

fn person_before(text: &str, at: usize) -> bool {
    let head = &text[..at];
    let start = head.char_indices().rev().nth(NEAR - 1).map(|(i, _)| i).unwrap_or(0);
    let line_start = head.rfind('\n').map(|i| i + 1).unwrap_or(0);
    PERSON.is_match(&head[start.max(line_start)..])
}

/// 写入前检查：没开「在记忆中包含敏感话题」时，命中就拒绝
pub fn check(item: &MemoryItem) -> Result<(), String> {
    if crate::settings::load().memory.sensitive_topics {
        return Ok(());
    }
    check_with(item, false)
}

pub fn check_with(item: &MemoryItem, allowed: bool) -> Result<(), String> {
    if allowed {
        return Ok(());
    }
    match topic_of(item) {
        Some(t) => Err(format!("这条涉及敏感个人话题（{t}），用户没有开启「在记忆中包含敏感话题」（设置 → 记忆），没有写入。不要换个说法再写")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, title: &str, body: &str) -> MemoryItem {
        MemoryItem { kind: kind.into(), title: title.into(), description: String::new(), body: body.into(), ..Default::default() }
    }

    #[test]
    fn user_facts_about_health_are_sensitive() {
        assert_eq!(topic_of(&item("user", "用户最近确诊了焦虑症", "")), Some("健康"));
        assert_eq!(topic_of(&item("user", "用户是基督徒", "")), Some("宗教信仰"));
        assert_eq!(topic_of(&item("project", "进展", "用户说他的月薪大概三万")), Some("个人财务"));
        assert!(check_with(&item("user", "用户最近确诊了焦虑症", ""), false).is_err());
        assert!(check_with(&item("user", "用户最近确诊了焦虑症", ""), true).is_ok());
    }

    #[test]
    fn technical_memories_are_not_blocked() {
        // 医疗、财务类项目的技术记忆：没有指人的词就不算
        assert_eq!(topic_of(&item("project", "病历模块的分页接口", "病历列表按住院号排序，诊断日志写到 logs/")), None);
        assert_eq!(topic_of(&item("pitfall", "工资表导出", "工资是按 BigDecimal 算的，别用 double")), None);
        assert_eq!(topic_of(&item("project", "诊断日志开关", "设置 → 数据 → 诊断日志")), None);
        assert_eq!(topic_of(&item("user", "用户偏好简体中文", "回复先给结论")), None);
    }
}
