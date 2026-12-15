//! 查询里的时间说法 → 日期窗口（08 第七节第 2 项第 1 条）。规则解析，不用模型。
//!
//! - 认：今天、昨天、前天、本周 / 上周、周三 / 上周三、本月 / 上个月、今年 / 去年、N 天 / 周 / 个月前、最近 N 天、
//!   「12 月」「12-03」「12月3日」「2026-12-03」、Q4 / 第四季度、上半年；英文 today、yesterday、last week、3 days ago、
//!   past 2 weeks、in December、Dec 3、Q4 2025 等。
//! - 基准日期 `anchor` 由调用方传：在线检索用今天，检索回放用当时的提问时间（不然 20 天前的「昨天」会算错）。
//! - 只给出第一个认出的时间说法；没写年份的月、日落在基准日期之后时算去年的。
//! - 窗口是软条件：检索里作为一路加入 RRF，不做硬过滤；`strip` 把这段说法从查询里拿掉，免得「昨天」当关键词去匹配。

use std::sync::LazyLock;

use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone};
use regex::{Captures, Regex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// 原查询里这段说法的字节范围
    pub start: usize,
    pub end: usize,
}

impl Window {
    pub fn from_str(&self) -> String {
        self.from.format("%Y-%m-%d").to_string()
    }

    pub fn to_str(&self) -> String {
        self.to.format("%Y-%m-%d").to_string()
    }

    /// 本地时间的毫秒范围 [from 00:00, to 24:00)
    pub fn ms_range(&self) -> (i64, i64) {
        let at = |d: NaiveDate| Local.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap_or_default()).earliest().map(|t| t.timestamp_millis()).unwrap_or(0);
        (at(self.from), at(self.to + Duration::days(1)))
    }

    pub fn contains(&self, date: &str) -> bool {
        NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok_and(|d| d >= self.from && d <= self.to)
    }

    /// 「12-01～12-07」（跨年时带年份）
    pub fn label(&self) -> String {
        if self.from == self.to {
            self.from_str()
        } else {
            format!("{}～{}", self.from_str(), self.to_str())
        }
    }
}

/// 基准日期：`YYYY-MM-DD`，没有或认不出时用今天
pub fn anchor_of(date: Option<&str>) -> NaiveDate {
    date.and_then(|d| NaiveDate::parse_from_str(d.get(..10).unwrap_or(d), "%Y-%m-%d").ok()).unwrap_or_else(|| Local::now().date_naive())
}

/// 毫秒时间戳 → 本地日期（回放用提问时间作基准）
pub fn anchor_of_ms(ms: i64) -> NaiveDate {
    Local.timestamp_millis_opt(ms).single().map(|t| t.date_naive()).unwrap_or_else(|| Local::now().date_naive())
}

/// 把认出的时间说法从查询里拿掉（剩下的是内容词）
pub fn strip(query: &str, w: &Window) -> String {
    let mut s = String::with_capacity(query.len());
    s.push_str(query.get(..w.start).unwrap_or_default());
    s.push(' ');
    s.push_str(query.get(w.end..).unwrap_or_default());
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ─── 数字、日期工具 ──────────────────────────────────────────────────────────

/// 阿拉伯数字、中文数字（一～九十九、两、几 = 3、半 = 0.5 由调用方处理）、英文数字词
fn num(s: &str) -> Option<i64> {
    let s = s.trim().to_lowercase();
    if let Ok(n) = s.parse::<i64>() {
        return Some(n);
    }
    let en = match s.as_str() {
        "a" | "an" | "one" => Some(1),
        "two" | "a couple of" | "couple of" | "a couple" => Some(2),
        "three" | "a few" | "few" | "several" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        _ => None,
    };
    if en.is_some() {
        return en;
    }
    let digit = |c: char| match c {
        '零' => Some(0),
        '一' => Some(1),
        '二' | '两' => Some(2),
        '三' | '几' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    };
    let cs: Vec<char> = s.chars().collect();
    match cs.as_slice() {
        [c] if *c == '十' => Some(10),
        [c] => digit(*c),
        ['十', b] => Some(10 + digit(*b)?),
        [a, '十'] => Some(digit(*a)? * 10),
        [a, '十', b] => Some(digit(*a)? * 10 + digit(*b)?),
        _ => None,
    }
}

fn ymd(y: i32, m: u32, d: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(y, m, d)
}

fn month_range(y: i32, m: u32) -> Option<(NaiveDate, NaiveDate)> {
    let first = ymd(y, m, 1)?;
    let next = if m == 12 { ymd(y + 1, 1, 1)? } else { ymd(y, m + 1, 1)? };
    Some((first, next - Duration::days(1)))
}

fn year_range(y: i32) -> Option<(NaiveDate, NaiveDate)> {
    Some((ymd(y, 1, 1)?, ymd(y, 12, 31)?))
}

fn quarter_range(y: i32, q: u32) -> Option<(NaiveDate, NaiveDate)> {
    let (a, _) = month_range(y, (q - 1) * 3 + 1)?;
    let (_, b) = month_range(y, q * 3)?;
    Some((a, b))
}

fn week_start(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

/// 往前推 n 个月（日取 1 号）
fn months_back(d: NaiveDate, n: i64) -> (i32, u32) {
    let total = d.year() as i64 * 12 + d.month0() as i64 - n;
    ((total.div_euclid(12)) as i32, (total.rem_euclid(12) + 1) as u32)
}

/// 没写年份：落在基准日期之后的算去年
fn infer_year(m: u32, d: Option<u32>, anchor: NaiveDate) -> i32 {
    let later = (m, d.unwrap_or(1)) > (anchor.month(), if d.is_some() { anchor.day() } else { 1 });
    if later { anchor.year() - 1 } else { anchor.year() }
}

/// 「去年」「2025年」「last year」这类年份前缀（没有返回 None）
fn year_prefix(s: Option<&str>, anchor: NaiveDate) -> Option<i32> {
    let s = s?.trim().to_lowercase();
    match s.as_str() {
        "" => None,
        "今年" | "本年" | "this year" => Some(anchor.year()),
        "去年" | "last year" => Some(anchor.year() - 1),
        "前年" => Some(anchor.year() - 2),
        y => y.trim_end_matches('年').trim().parse().ok(),
    }
}

fn weekday_index(s: &str) -> Option<u32> {
    let s = s.to_lowercase();
    Some(match s.as_str() {
        "一" | "1" | "monday" => 0,
        "二" | "2" | "tuesday" => 1,
        "三" | "3" | "wednesday" => 2,
        "四" | "4" | "thursday" => 3,
        "五" | "5" | "friday" => 4,
        "六" | "6" | "saturday" => 5,
        "日" | "天" | "7" | "sunday" => 6,
        _ => return None,
    })
}

fn month_of_name(s: &str) -> Option<u32> {
    let s = s.to_lowercase();
    let s = s.trim_end_matches('.');
    const NAMES: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    NAMES.iter().position(|n| s.starts_with(n)).map(|i| i as u32 + 1)
}

// ─── 规则 ────────────────────────────────────────────────────────────────────

type Rule = (&'static LazyLock<Regex>, fn(&Captures, NaiveDate) -> Option<(NaiveDate, NaiveDate)>, bool);

const CN_NUM: &str = r"(?:\d{1,3}|[一二两三四五六七八九十几半]{1,3})";

static FULL_DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{4})\s*[-/.年]\s*(\d{1,2})\s*[-/.月]\s*(\d{1,2})\s*[日号]?").unwrap());
static YEAR_MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{4})\s*(?:年\s*(\d{1,2})\s*月份?|-(\d{1,2}))").unwrap());
static CN_MONTH_DAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(去年|今年|前年)?\s*(\d{1,2}|十[一二]?|[一二三四五六七八九])\s*月\s*(\d{1,2}|[一二三]?十[一二三四五六七八九]?|[一二三四五六七八九])\s*[日号]").unwrap());
static NUM_MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,2})[-/](\d{1,2})").unwrap());
static HALF_YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(去年|今年|前年|\d{4}\s*年)?\s*(上|下)半年").unwrap());
static QUARTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(去年|今年|前年|last year|this year|\d{4}\s*年?)?\s*(?:q([1-4])|第?([一二三四1-4])\s*季度)(?:\s*(\d{4}))?").unwrap()
});
static CN_MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(去年|今年|前年|\d{4}\s*年)?\s*(\d{1,2}|十[一二]?|[一二三四五六七八九])\s*月份?").unwrap());
static CN_YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{4})\s*年").unwrap());
static CN_DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"大前天|前天|昨天|昨日|昨晚|昨儿|今天|今日|今早|今晚|今儿|刚才|刚刚").unwrap());
static CN_WEEKDAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(上上|上|这|本)?个?(?:周|星期|礼拜)([一二三四五六日天1-7])").unwrap());
static CN_AGO: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"({CN_NUM})\s*(天|日|周|个星期|星期|个礼拜|个月|年)(?:以)?前")).unwrap());
static CN_RECENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?:最近|近|过去|这)\s*的?\s*({CN_NUM})\s*(天|日|周|个星期|星期|个礼拜|个月|月|年)")).unwrap());
static CN_REL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"上上周|上上个月|上周|上星期|上个星期|上礼拜|上个礼拜|本周|这周|这星期|这个星期|本星期|这礼拜|这个礼拜|上个月|上月|本月|这个月|这月|今年|本年|去年|前年").unwrap());

static EN_DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(the\s+)?day\s+before\s+yesterday|yesterday|today|tonight|this\s+(?:morning|afternoon|evening)").unwrap());
static EN_AGO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(\d{1,3}|an?|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|a\s+couple\s+of|a\s+few|several)\s+(day|week|month|year)s?\s+ago").unwrap());
static EN_RECENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:last|past|previous|recent)\s+(\d{1,3}|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|few|couple\s+of)\s+(day|week|month|year)s?").unwrap());
static EN_REL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(this|current|last|previous|past)\s+(week|month|year)").unwrap());
static EN_WEEKDAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(last|this|on)?\s*(monday|tuesday|wednesday|thursday|friday|saturday|sunday)").unwrap());
const EN_MONTHS: &str = r"january|february|march|april|may|june|july|august|september|october|november|december|jan|feb|mar|apr|jun|jul|aug|sept|sep|oct|nov|dec";
static EN_MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)({EN_MONTHS})\.?\s+(\d{{1,2}})(?:st|nd|rd|th)?(?:,?\s+(\d{{4}}))?")).unwrap());
static EN_DAY_MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)(\d{{1,2}})(?:st|nd|rd|th)?\s+(?:of\s+)?({EN_MONTHS})(?:,?\s+(\d{{4}}))?")).unwrap());
static EN_MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)(in|since|during|of|last|this)?\s*({EN_MONTHS})\.?(?:\s+(\d{{4}}))?")).unwrap());

fn r_full_date(c: &Captures, _a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let d = ymd(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?)?;
    Some((d, d))
}

fn r_year_month(c: &Captures, _a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let m = c.get(2).or(c.get(3))?.as_str().parse().ok()?;
    month_range(c[1].parse().ok()?, m)
}

fn r_cn_month_day(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let m = num(&c[2])? as u32;
    let d = num(&c[3])? as u32;
    let y = year_prefix(c.get(1).map(|x| x.as_str()), a).unwrap_or_else(|| infer_year(m, Some(d), a));
    let day = ymd(y, m, d)?;
    Some((day, day))
}

fn r_num_month_day(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let (m, d): (u32, u32) = (c[1].parse().ok()?, c[2].parse().ok()?);
    if c[1].len() + c[2].len() < 3 {
        return None;
    }
    let day = ymd(infer_year(m, Some(d), a), m, d)?;
    Some((day, day))
}

fn r_half_year(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let y = year_prefix(c.get(1).map(|x| x.as_str()), a).unwrap_or(a.year());
    if &c[2] == "上" {
        Some((ymd(y, 1, 1)?, ymd(y, 6, 30)?))
    } else {
        Some((ymd(y, 7, 1)?, ymd(y, 12, 31)?))
    }
}

fn r_quarter(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let q = c.get(2).or(c.get(3)).and_then(|x| num(x.as_str()))? as u32;
    if !(1..=4).contains(&q) {
        return None;
    }
    let y = year_prefix(c.get(1).map(|x| x.as_str()), a).or_else(|| c.get(4).and_then(|x| x.as_str().parse().ok())).unwrap_or_else(|| {
        let start = (q - 1) * 3 + 1;
        if start > a.month() { a.year() - 1 } else { a.year() }
    });
    quarter_range(y, q)
}

fn r_cn_month(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let m = num(&c[2])? as u32;
    if !(1..=12).contains(&m) {
        return None;
    }
    let y = year_prefix(c.get(1).map(|x| x.as_str()), a).unwrap_or_else(|| infer_year(m, None, a));
    month_range(y, m)
}

fn r_cn_year(c: &Captures, _a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    year_range(c[1].parse().ok()?)
}

fn r_cn_day(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let back = match &c[0] {
        "大前天" => 3,
        "前天" => 2,
        "昨天" | "昨日" | "昨晚" | "昨儿" => 1,
        _ => 0,
    };
    let d = a - Duration::days(back);
    Some((d, d))
}

fn r_cn_weekday(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let i = weekday_index(&c[2])? as i64;
    let this = week_start(a) + Duration::days(i);
    let d = match c.get(1).map(|x| x.as_str()) {
        Some("上") => this - Duration::days(7),
        Some("上上") => this - Duration::days(14),
        Some(_) => this,
        // 只说「周三」：本周的还没到就算上周的
        None => if this > a { this - Duration::days(7) } else { this },
    };
    Some((d, d))
}

/// 「N 个单位」的天数跨度（半个月 = 15 天、半年 = 182 天）
fn span_days(n: &str, unit: &str) -> Option<i64> {
    let half = n.trim() == "半";
    let k = if half { 1 } else { num(n)? };
    let per = match unit.to_lowercase().as_str() {
        "天" | "日" | "day" => 1,
        "周" | "个星期" | "星期" | "个礼拜" | "week" => 7,
        "个月" | "月" | "month" => 30,
        "年" | "year" => 365,
        _ => return None,
    };
    Some(if half { per / 2 } else { k * per })
}

fn ago(n: i64, unit: &str, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    match unit.to_lowercase().as_str() {
        "天" | "日" | "day" => {
            let d = a - Duration::days(n);
            Some((d - Duration::days(1), (d + Duration::days(1)).min(a)))
        }
        "周" | "个星期" | "星期" | "个礼拜" | "week" => {
            let d = a - Duration::days(7 * n);
            Some((d - Duration::days(3), (d + Duration::days(3)).min(a)))
        }
        "个月" | "month" => {
            let (y, m) = months_back(a, n);
            month_range(y, m)
        }
        "年" | "year" => year_range(a.year() - n as i32),
        _ => None,
    }
}

fn r_cn_ago(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    ago(num(&c[1])?, &c[2], a)
}

fn r_recent(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let n = c[1].split_whitespace().collect::<Vec<_>>().join(" ");
    let days = span_days(&n, &c[2])?;
    if days <= 0 {
        return None;
    }
    Some((a - Duration::days(days), a))
}

fn r_cn_rel(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let ws = week_start(a);
    match &c[0] {
        "上上周" => Some((ws - Duration::days(14), ws - Duration::days(8))),
        "上周" | "上星期" | "上个星期" | "上礼拜" | "上个礼拜" => Some((ws - Duration::days(7), ws - Duration::days(1))),
        "本周" | "这周" | "这星期" | "这个星期" | "本星期" | "这礼拜" | "这个礼拜" => Some((ws, a)),
        "上个月" | "上月" => {
            let (y, m) = months_back(a, 1);
            month_range(y, m)
        }
        "上上个月" => {
            let (y, m) = months_back(a, 2);
            month_range(y, m)
        }
        "本月" | "这个月" | "这月" => Some((ymd(a.year(), a.month(), 1)?, a)),
        "今年" | "本年" => Some((ymd(a.year(), 1, 1)?, a)),
        "去年" => year_range(a.year() - 1),
        "前年" => year_range(a.year() - 2),
        _ => None,
    }
}

fn r_en_day(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let s = c[0].to_lowercase();
    let back = if s.contains("before") {
        2
    } else if s == "yesterday" {
        1
    } else {
        0
    };
    let d = a - Duration::days(back);
    Some((d, d))
}

fn r_en_ago(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let n = c[1].split_whitespace().collect::<Vec<_>>().join(" ");
    ago(num(&n)?, &c[2], a)
}

fn r_en_rel(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let which = c[1].to_lowercase();
    let unit = c[2].to_lowercase();
    let ws = week_start(a);
    match (which.as_str(), unit.as_str()) {
        ("this" | "current", "week") => Some((ws, a)),
        ("last" | "previous", "week") => Some((ws - Duration::days(7), ws - Duration::days(1))),
        ("past", "week") => Some((a - Duration::days(7), a)),
        ("this" | "current", "month") => Some((ymd(a.year(), a.month(), 1)?, a)),
        ("last" | "previous", "month") => {
            let (y, m) = months_back(a, 1);
            month_range(y, m)
        }
        ("past", "month") => Some((a - Duration::days(30), a)),
        ("this" | "current", "year") => Some((ymd(a.year(), 1, 1)?, a)),
        ("last" | "previous", "year") => year_range(a.year() - 1),
        ("past", "year") => Some((a - Duration::days(365), a)),
        _ => None,
    }
}

fn r_en_weekday(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let i = weekday_index(&c[2])? as i64;
    let this = week_start(a) + Duration::days(i);
    let d = match c.get(1).map(|x| x.as_str().to_lowercase()).as_deref() {
        Some("last") => this - Duration::days(7),
        Some("this") => this,
        _ => if this > a { this - Duration::days(7) } else { this },
    };
    Some((d, d))
}

fn r_en_month_day(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let m = month_of_name(&c[1])?;
    let d: u32 = c[2].parse().ok()?;
    let y = c.get(3).and_then(|x| x.as_str().parse().ok()).unwrap_or_else(|| infer_year(m, Some(d), a));
    let day = ymd(y, m, d)?;
    Some((day, day))
}

fn r_en_day_month(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let m = month_of_name(&c[2])?;
    let d: u32 = c[1].parse().ok()?;
    let y = c.get(3).and_then(|x| x.as_str().parse().ok()).unwrap_or_else(|| infer_year(m, Some(d), a));
    let day = ymd(y, m, d)?;
    Some((day, day))
}

fn r_en_month(c: &Captures, a: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let name = c[2].to_lowercase();
    let lead = c.get(1).map(|x| x.as_str().to_lowercase());
    // may / march 也是普通英文词：要有 in / since 之类的前缀或年份才算月份
    if matches!(name.as_str(), "may" | "march" | "mar") && lead.is_none() && c.get(3).is_none() {
        return None;
    }
    let m = month_of_name(&name)?;
    let y = match (c.get(3).and_then(|x| x.as_str().parse().ok()), lead.as_deref()) {
        (Some(y), _) => y,
        (None, Some("last")) => if m >= a.month() { a.year() - 1 } else { a.year() },
        (None, Some("this")) => a.year(),
        _ => infer_year(m, None, a),
    };
    month_range(y, m)
}

/// 按优先级排：具体的在前。第三项：是不是英文规则（英文的要求前后不是 ASCII 字母数字，免得匹配到单词中间）
static RULES: [Rule; 21] = [
    (&FULL_DATE, r_full_date, false),
    (&YEAR_MONTH, r_year_month, false),
    (&CN_MONTH_DAY, r_cn_month_day, false),
    (&EN_MONTH_DAY, r_en_month_day, true),
    (&EN_DAY_MONTH, r_en_day_month, true),
    (&NUM_MONTH_DAY, r_num_month_day, false),
    (&HALF_YEAR, r_half_year, false),
    (&QUARTER, r_quarter, true),
    (&CN_AGO, r_cn_ago, false),
    (&CN_RECENT, r_recent, false),
    (&EN_AGO, r_en_ago, true),
    (&EN_RECENT, r_recent, true),
    (&CN_MONTH, r_cn_month, false),
    (&CN_YEAR, r_cn_year, false),
    (&CN_WEEKDAY, r_cn_weekday, false),
    (&CN_DAY, r_cn_day, false),
    (&CN_REL, r_cn_rel, false),
    (&EN_DAY, r_en_day, true),
    (&EN_REL, r_en_rel, true),
    (&EN_WEEKDAY, r_en_weekday, true),
    (&EN_MONTH, r_en_month, true),
];

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 匹配两边的字符检查：数字规则不能是更长数字 / 版本号 / 范围的一部分；英文规则不能在单词、域名、路径中间
fn bounded(q: &str, start: usize, end: usize, english: bool, re: &Regex) -> bool {
    let before = q[..start].chars().next_back();
    let after = q[end..].chars().next();
    let first = q[start..end].chars().next();
    let last = q[start..end].chars().next_back();
    if english {
        if (is_word(before) && is_word(first)) || (is_word(after) && is_word(last)) {
            return false;
        }
        // monday.com、src/q4 这类
        if matches!(before, Some('.' | '/')) || (matches!(after, Some('.' | '/')) && q[end + 1..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric())) {
            return false;
        }
    }
    let digitish = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '/' | ':'));
    if first.is_some_and(|c| c.is_ascii_digit()) && digitish(before) {
        return false;
    }
    if last.is_some_and(|c| c.is_ascii_digit()) && digitish(after) {
        return false;
    }
    let rest = q[end..].trim_start();
    // 「3-5 天」「12/03 个」是数量范围，不是日期
    if std::ptr::eq(re, &*NUM_MONTH_DAY) && ["天", "日", "个", "周", "次", "条", "分", "小时", "号", "年", "月", "%", "页", "行"].iter().any(|u| rest.starts_with(u)) {
        return false;
    }
    // 「N 月前 / 后 / 内」是时长，不是月份
    if std::ptr::eq(re, &*CN_MONTH) && (rest.starts_with('前') || rest.starts_with('后') || rest.starts_with('内')) {
        return false;
    }
    // 「每周一」是频率，不是哪一天
    if std::ptr::eq(re, &*CN_WEEKDAY) && before == Some('每') {
        return false;
    }
    true
}

/// 认出查询里的第一个时间说法（按规则优先级），给出日期窗口；认不出返回 None
pub fn parse(query: &str, anchor: NaiveDate) -> Option<Window> {
    for (re, f, english) in RULES.iter() {
        for c in re.captures_iter(query) {
            let m = c.get(0)?;
            let (start, end) = trim_span(query, m.start(), m.end());
            if start >= end || !bounded(query, start, end, *english, re) {
                continue;
            }
            if let Some((from, to)) = f(&c, anchor) {
                if from <= to {
                    return Some(Window { from, to, start, end });
                }
            }
        }
    }
    None
}

/// 去掉匹配两头的空白（正则里可选前缀没匹配上时会带空格）
fn trim_span(q: &str, mut start: usize, mut end: usize) -> (usize, usize) {
    let s = &q[start..end];
    start += s.len() - s.trim_start().len();
    end -= s.len() - s.trim_end().len();
    (start, end.max(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 基准：2026-12-08（周二）
    fn a() -> NaiveDate {
        ymd(2026, 12, 8).unwrap()
    }

    fn w(q: &str) -> Option<(String, String)> {
        parse(q, a()).map(|w| (w.from_str(), w.to_str()))
    }

    fn is(q: &str, from: &str, to: &str) {
        assert_eq!(w(q), Some((from.to_string(), to.to_string())), "{q}");
    }

    #[test]
    fn chinese_30() {
        is("今天定的方案", "2026-12-08", "2026-12-08");
        is("昨天改的检索", "2026-12-07", "2026-12-07");
        is("前天那个报错", "2026-12-06", "2026-12-06");
        is("大前天讨论的", "2026-12-05", "2026-12-05");
        is("昨晚的构建失败", "2026-12-07", "2026-12-07");
        is("上周定的接入方案", "2026-11-30", "2026-12-06");
        is("本周做了什么", "2026-12-07", "2026-12-08");
        is("这个星期的进展", "2026-12-07", "2026-12-08");
        is("上上周的会议", "2026-11-23", "2026-11-29");
        is("上个月的 Dreaming", "2026-11-01", "2026-11-30");
        is("本月的问题", "2026-12-01", "2026-12-08");
        is("今年的决定", "2026-01-01", "2026-12-08");
        is("去年的方案", "2025-01-01", "2025-12-31");
        is("3 天前的改动", "2026-12-04", "2026-12-06");
        is("三天前的改动", "2026-12-04", "2026-12-06");
        is("两周前说的", "2026-11-21", "2026-11-27");
        is("2 个月前的结论", "2026-10-01", "2026-10-31");
        is("最近 7 天的记忆", "2026-12-01", "2026-12-08");
        is("最近一周的会话", "2026-12-01", "2026-12-08");
        is("近两个月的记录", "2026-10-09", "2026-12-08");
        is("过去三天", "2026-12-05", "2026-12-08");
        is("12 月的计划", "2026-12-01", "2026-12-31");
        is("11月份的计划", "2026-11-01", "2026-11-30");
        is("12-03 定稿的", "2026-12-03", "2026-12-03");
        is("12月3日的讨论", "2026-12-03", "2026-12-03");
        is("十二月三号的讨论", "2026-12-03", "2026-12-03");
        is("2026-11-26 调的排序参数", "2026-11-26", "2026-11-26");
        is("去年 Q4 的目标", "2025-10-01", "2025-12-31");
        is("第三季度的数据", "2026-07-01", "2026-09-30");
        is("上周三定的", "2026-12-02", "2026-12-02");
        is("周一的会", "2026-12-07", "2026-12-07");
        is("2025年3月的事", "2025-03-01", "2025-03-31");
        is("上半年的版本", "2026-01-01", "2026-06-30");
        is("12/05 的那次", "2026-12-05", "2026-12-05");
    }

    #[test]
    fn english_30() {
        is("what did we decide today", "2026-12-08", "2026-12-08");
        is("yesterday's build failure", "2026-12-07", "2026-12-07");
        is("the day before yesterday", "2026-12-06", "2026-12-06");
        is("fix from last week", "2026-11-30", "2026-12-06");
        is("this week progress", "2026-12-07", "2026-12-08");
        is("past week changes", "2026-12-01", "2026-12-08");
        is("last month review", "2026-11-01", "2026-11-30");
        is("this month plan", "2026-12-01", "2026-12-08");
        is("this year goals", "2026-01-01", "2026-12-08");
        is("last year's design", "2025-01-01", "2025-12-31");
        is("3 days ago", "2026-12-04", "2026-12-06");
        is("three days ago", "2026-12-04", "2026-12-06");
        is("a week ago", "2026-11-28", "2026-12-04");
        is("2 weeks ago", "2026-11-21", "2026-11-27");
        is("a month ago", "2026-11-01", "2026-11-30");
        is("a couple of days ago", "2026-12-05", "2026-12-07");
        is("last 7 days", "2026-12-01", "2026-12-08");
        is("past 2 weeks", "2026-11-24", "2026-12-08");
        is("previous three months", "2026-09-09", "2026-12-08");
        is("in December", "2026-12-01", "2026-12-31");
        is("since November", "2026-11-01", "2026-11-30");
        is("in may", "2026-05-01", "2026-05-31");
        is("Dec 3", "2026-12-03", "2026-12-03");
        is("December 3rd, 2025", "2025-12-03", "2025-12-03");
        is("3rd of December", "2026-12-03", "2026-12-03");
        is("Q4 2025 roadmap", "2025-10-01", "2025-12-31");
        is("q1 numbers", "2026-01-01", "2026-03-31");
        is("last monday", "2026-11-30", "2026-11-30");
        is("on Friday", "2026-12-04", "2026-12-04");
        is("2026-12-01 release", "2026-12-01", "2026-12-01");
        is("tonight's deploy", "2026-12-08", "2026-12-08");
        is("Jan 15", "2026-01-15", "2026-01-15");
    }

    #[test]
    fn not_time() {
        for q in [
            "how to configure the hook",
            "may I ask about the index",
            "march through the list",
            "版本 1.2.3 的变化",
            "3-5 天能做完",
            "1/2 的比例",
            "store.rs 第 300 行",
            "INDEX_VERSION 不要改",
            "monday.com 的接口",
            "sequence 和 request 的区别",
            "做了一个三个月的计划",
            "每周一次的整理",
            "secondary index",
            "decimal 精度",
        ] {
            assert_eq!(w(q), None, "{q}");
        }
    }

    #[test]
    fn anchor_and_strip() {
        // 回放 20 天前的「昨天」：用当时的基准日期
        let old = ymd(2026, 11, 18).unwrap();
        let win = parse("昨天定的检索方案", old).unwrap();
        assert_eq!((win.from_str(), win.to_str()), ("2026-11-17".to_string(), "2026-11-17".to_string()));
        assert_eq!(strip("昨天定的检索方案", &win), "定的检索方案");
        let win = parse("what changed last week in recall", a()).unwrap();
        assert_eq!(strip("what changed last week in recall", &win), "what changed in recall");
        // 没写年份、落在基准日期之后的算去年
        is("12月20日的发布", "2025-12-20", "2025-12-20");
        assert_eq!(anchor_of(Some("2026-11-18")), old);
        assert!(win.contains("2026-12-01") && !win.contains("2026-12-07"));
    }
}
