//! 直前情報(展示のあとに出る、公式サイトのレースごとのページ)の取得と読み取り。
//!
//! 取得は、利用者がキーを押したときに、そのレースの 1 ページだけ。実在のブラウザ(Firefox)が出すヘッダを付け、間隔と回数を制限する
//! (サイトポリシーは、大量のアクセスなど、運営に支障を与える行為を禁じている)。公式のページは、同梱も再配布もしない。
//! 読み取るのは、艇ごとの 体重・調整重量・展示タイム・チルト・プロペラ・部品交換と、スタート展示(コースの並びと ST)、水面気象。
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoatInfo {
    /// 枠(艇番)1〜6。
    pub frame: u8,
    pub weight: Option<f64>,
    pub adj_weight: Option<f64>,
    /// 展示タイム(秒)。
    pub et: Option<f64>,
    pub tilt: Option<f64>,
    pub propeller: Option<String>,
    pub parts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StartExh {
    pub boat: u8,
    /// 展示で並んだコース(上から 1、2、…)。
    pub course: u8,
    /// ST(秒)。フライングは負の値。
    pub st: Option<f64>,
    /// F(フライング)か L(出遅れ)。
    pub flag: Option<char>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Weather {
    pub as_of_race: Option<u32>,
    pub weather: Option<String>,
    pub wind: Option<f64>,
    pub wind_dir_code: Option<u32>,
    pub wave: Option<f64>,
    pub air_temp: Option<f64>,
    pub water_temp: Option<f64>,
    /// 安定板を使うレース(ページの題のラベル「安定板使用」)。
    pub stabilizer: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BeforeInfo {
    pub boats: Vec<BoatInfo>,
    pub start_exh: Vec<StartExh>,
    pub weather: Weather,
}

impl BeforeInfo {
    /// 6 艇とも展示タイムが出ているか(展示の前に取ると、展示タイムが空のまま)。
    /// ページに載っていない艇(欠場)の、0 から数えた番号。
    pub fn missing(&self) -> Vec<usize> {
        (0..6).filter(|&j| !self.boats.iter().any(|b| b.frame as usize == j + 1)).collect()
    }

    pub fn complete(&self) -> bool {
        // 欠場の艇があると、ページの艇は 6 艇に満たない(いる艇の展示タイムがそろっていればよい)
        self.boats.len() >= 3 && self.boats.iter().all(|b| b.et.is_some())
    }
}

fn re(p: &'static str, cell: &'static OnceLock<Regex>) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).expect("regex"))
}

/// タグを外して、文字の参照を戻し、前後の空白(全角も)を取る。
fn text(s: &str) -> String {
    static TAG: OnceLock<Regex> = OnceLock::new();
    let t = re(r"<[^>]*>", &TAG).replace_all(s, "");
    t.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace('\u{3000}', " ").trim().to_string()
}

fn num(s: &str) -> Option<f64> {
    let t = s.replace("&nbsp;", "");
    let t = t.trim();
    if t.is_empty() {
        None
    } else {
        t.parse::<f64>().ok()
    }
}

/// 数字(と小数点、負号)だけを残して読む(「4m」「5cm」「7.0℃」)。
fn num_in(s: &str) -> Option<f64> {
    let t: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    num(&t)
}

/// ページを読む。艇が 6 艇そろわなければ None(まだ公開されていない、ページの作りが変わった、など)。
pub fn parse(html: &str) -> Option<BeforeInfo> {
    static TBODY: OnceLock<Regex> = OnceLock::new();
    static TD4: OnceLock<Regex> = OnceLock::new();
    static TD2: OnceLock<Regex> = OnceLock::new();
    static LABEL: OnceLock<Regex> = OnceLock::new();
    static NUMS: OnceLock<Regex> = OnceLock::new();
    static TIMES: OnceLock<Regex> = OnceLock::new();
    static ASOF: OnceLock<Regex> = OnceLock::new();
    static UNIT: OnceLock<Regex> = OnceLock::new();
    static DATA: OnceLock<Regex> = OnceLock::new();
    static TITLE: OnceLock<Regex> = OnceLock::new();
    static WDIR: OnceLock<Regex> = OnceLock::new();
    let mut out = BeforeInfo::default();
    static STAB: OnceLock<Regex> = OnceLock::new();
    out.weather.stabilizer = re(r">\s*安定板使用\s*<", &STAB).is_match(html);
    for cap in re(r#"(?s)<tbody class="is-fs12\s*">(.*?)</tbody>"#, &TBODY).captures_iter(html) {
        let body = &cap[1];
        let td4: Vec<String> = re(r#"(?s)<td[^>]*rowspan="4"[^>]*>(.*?)</td>"#, &TD4).captures_iter(body).map(|c| c[1].to_string()).collect();
        if td4.len() < 7 {
            continue;
        }
        let Some(frame) = num(&text(&td4[0])).map(|f| f as u8) else { continue };
        let td2: Vec<String> = re(r#"(?s)<td[^>]*rowspan="2"[^>]*>(.*?)</td>"#, &TD2).captures_iter(body).map(|c| c[1].to_string()).collect();
        let weight = td2.first().and_then(|w| num(&text(w).replace("kg", "")));
        let adj_weight = td2.get(1).and_then(|w| num(&text(w)));
        let parts: Vec<String> = re(r#"(?s)<span class="label4[^"]*">(.*?)</span>"#, &LABEL).captures_iter(&td4[6]).map(|c| text(&c[1])).collect();
        let prop = text(&td4[5]);
        out.boats.push(BoatInfo {
            frame,
            weight,
            adj_weight,
            et: num(&text(&td4[3])),
            tilt: num(&text(&td4[4])),
            propeller: if prop.is_empty() { None } else { Some(prop) },
            parts,
        });
    }
    // 欠場の艇があると、艇は 6 艇に満たない
    if out.boats.len() < 3 || out.boats.len() > 6 {
        return None;
    }
    if let Some(k) = html.find("スタート展示") {
        let seg = &html[k..];
        let nums: Vec<u8> = re(r#"table1_boatImage1Number is-type\d">(\d)</span>"#, &NUMS).captures_iter(seg).filter_map(|c| c[1].parse().ok()).collect();
        let times: Vec<String> = re(r#"(?s)table1_boatImage1Time[^"]*">(.*?)</span>"#, &TIMES).captures_iter(seg).map(|c| text(&c[1])).collect();
        for (i, (n, t)) in nums.iter().zip(times.iter()).enumerate() {
            let flag = t.chars().next().filter(|c| matches!(c, 'F' | 'L'));
            let v = num(if flag.is_some() { &t[1..] } else { t });
            out.start_exh.push(StartExh { boat: *n, course: i as u8 + 1, st: v.map(|v| if flag == Some('F') { -v } else { v }), flag });
        }
    }
    if let Some(k) = html.find("class=\"weather1\"") {
        let seg = &html[k..];
        let w = &mut out.weather;
        w.as_of_race = re(r"水面気象情報[\s\u{3000}]*(\d+)R時点", &ASOF).captures(seg).and_then(|c| c[1].parse().ok());
        // 気温(is-direction)、天候(is-weather)、風速(is-wind)、風向(is-windDirection)、水温(is-waterTemperature)、波高(is-wave)
        let mut units: HashMap<String, String> = HashMap::new();
        let starts: Vec<(usize, String)> = re(r#"<div class="weather1_bodyUnit is-(\w+)">"#, &UNIT).captures_iter(seg).map(|c| (c.get(0).unwrap().end(), c[1].to_string())).collect();
        for (i, (s, name)) in starts.iter().enumerate() {
            let e = starts.get(i + 1).map(|x| x.0).unwrap_or(seg.len());
            units.insert(name.clone(), seg[*s..e].to_string());
        }
        let data = |n: &str| units.get(n).and_then(|u| re(r#"(?s)weather1_bodyUnitLabelData">(.*?)</span>"#, &DATA).captures(u).map(|c| text(&c[1])));
        w.air_temp = data("direction").and_then(|d| num_in(&d));
        w.wind = data("wind").and_then(|d| num_in(&d));
        w.water_temp = data("waterTemperature").and_then(|d| num_in(&d));
        w.wave = data("wave").and_then(|d| num_in(&d));
        w.weather = units.get("weather").and_then(|u| re(r#"(?s)weather1_bodyUnitLabelTitle">(.*?)</span>"#, &TITLE).captures(u).map(|c| text(&c[1])));
        w.wind_dir_code = units.get("windDirection").and_then(|u| re(r"is-wind(\d+)", &WDIR).captures(u).and_then(|c| c[1].parse().ok()));
    }
    Some(out)
}

// ---------- 取得 ----------

pub fn url(ymd: &str, venue: u32, rno: u32) -> String {
    format!("https://www.boatrace.jp/owpc/pc/race/beforeinfo?rno={rno}&jcd={venue:02}&hd={ymd}")
}

/// 実在のブラウザ(Firefox)が、ページを開くときに送るヘッダ。出走表のページから移ってきた形にする(Referer)。
/// 個人や端末を表す値は入れない。Accept-Encoding は curl の --compressed が付ける。
pub fn browser_headers(ymd: &str, venue: u32, rno: u32) -> Vec<String> {
    vec![
        format!("User-Agent: {}", crate::data::USER_AGENT),
        "Accept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".into(),
        "Accept-Language: ja,en-US;q=0.7,en;q=0.3".into(),
        format!("Referer: https://www.boatrace.jp/owpc/pc/race/racelist?rno={rno}&jcd={venue:02}&hd={ymd}"),
        "Upgrade-Insecure-Requests: 1".into(),
        "Sec-Fetch-Dest: document".into(),
        "Sec-Fetch-Mode: navigate".into(),
        "Sec-Fetch-Site: same-origin".into(),
        "Sec-Fetch-User: ?1".into(),
        "Connection: keep-alive".into(),
    ]
}

/// 取得の制限。間隔(どのレースも、続けて取らない)、同じレースの再取得、1 時間あたりの回数。
pub struct Limiter {
    last: Option<Instant>,
    per_race: HashMap<String, Instant>,
    hour: VecDeque<Instant>,
    /// 直前に断った理由が、時間がたてば取れるもの(間隔、同じレースの再取得)のとき、あと何秒か。
    pub wait: Option<Duration>,
}

pub const MIN_GAP: Duration = Duration::from_secs(5);
pub const RACE_COOLDOWN: Duration = Duration::from_secs(60);
pub const MAX_PER_HOUR: usize = 30;

impl Limiter {
    pub fn new() -> Limiter {
        Limiter { last: None, per_race: HashMap::new(), hour: VecDeque::new(), wait: None }
    }

    /// 取ってよいか。よければ記録して Ok。だめなら、利用者に出す文を返す(記録しない)。
    pub fn allow(&mut self, now: Instant, key: &str) -> Result<(), String> {
        self.wait = None;
        while self.hour.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(3600)) {
            self.hour.pop_front();
        }
        if let Some(t) = self.per_race.get(key) {
            let since = now.duration_since(*t);
            if since < RACE_COOLDOWN {
                self.wait = Some(RACE_COOLDOWN - since);
                return Err(format!("あと{}秒で再取得できます", (RACE_COOLDOWN - since).as_secs() + 1));
            }
        }
        if let Some(t) = self.last {
            let since = now.duration_since(t);
            if since < MIN_GAP {
                self.wait = Some(MIN_GAP - since);
                return Err(format!("あと{}秒で再取得できます", (MIN_GAP - since).as_secs() + 1));
            }
        }
        if self.hour.len() >= MAX_PER_HOUR {
            return Err("1 時間に取れる回数に達しました。しばらくしてから取ってください".into());
        }
        self.last = Some(now);
        self.per_race.insert(key.to_string(), now);
        self.hour.push_back(now);
        Ok(())
    }

    /// 相手に届かなかった取得(通信の失敗)は、再取得の待ちに数えない。
    pub fn forget_race(&mut self, key: &str) {
        self.per_race.remove(key);
    }

    /// サイトに接続する前に失敗した取得は、1 時間の回数にも数えない。
    pub fn forget_hour(&mut self) {
        self.hour.pop_back();
    }
}

static LIMITER: OnceLock<Mutex<Limiter>> = OnceLock::new();

/// 直前の取得が、間隔の待ちで断られたときの、あと何ミリ秒か(取り出すと 0 に戻る)。
pub static WAIT_MS: AtomicU64 = AtomicU64::new(0);

pub fn take_wait() -> Option<Duration> {
    match WAIT_MS.swap(0, Ordering::SeqCst) {
        0 => None,
        ms => Some(Duration::from_millis(ms)),
    }
}

/// 直前の取得が、通信そのものの失敗で終わったか(取り出すと false に戻す)。
pub static LAST_NET_FAIL: AtomicBool = AtomicBool::new(false);

pub fn take_net_fail() -> bool {
    LAST_NET_FAIL.swap(false, Ordering::SeqCst)
}

/// 直前の取得が、サイトに接続する前に失敗したか(取り出すと false に戻す)。
static UNREACHED: AtomicBool = AtomicBool::new(false);

pub fn take_unreached() -> bool {
    UNREACHED.swap(false, Ordering::SeqCst)
}

/// 制限を確かめて、そのレースのページを取り、読む。
pub fn fetch(ymd: &str, venue: u32, rno: u32) -> Result<BeforeInfo, String> {
    let key = format!("{ymd}-{venue}-{rno}");
    {
        let mut l = LIMITER.get_or_init(|| Mutex::new(Limiter::new())).lock().map_err(|_| "内部の状態が壊れています".to_string())?;
        if let Err(m) = l.allow(Instant::now(), &key) {
            // 時間がたてば取れる断りは、あと何秒かを残す(画面がカウントダウンで出す)
            if let Some(w) = l.wait {
                WAIT_MS.store(w.as_millis() as u64 + 1, Ordering::SeqCst);
            }
            return Err(m);
        }
    }
    let mut args: Vec<String> = ["-sSL", "--compressed", "--connect-timeout", "10", "--max-time", "25", "--max-filesize", "2097152"].iter().map(|s| s.to_string()).collect();
    for h in browser_headers(ymd, venue, rno) {
        args.push("-H".into());
        args.push(h);
    }
    args.push("-f".into());
    args.push(url(ymd, venue, rno));
    let out = std::process::Command::new("curl").args(&args).output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        if crate::data::is_net_code(out.status.code()) {
            // 通信そのものの失敗。サイトには届いていないので、再取得の待ちは付けない。Wi-Fi のつなぎ直しの数え方にも足す
            crate::data::NET_FAILS.fetch_add(1, Ordering::SeqCst);
            LAST_NET_FAIL.store(true, Ordering::SeqCst);
            let unreached = crate::data::is_unreached(out.status.code(), &String::from_utf8_lossy(&out.stderr));
            UNREACHED.store(unreached, Ordering::SeqCst);
            if let Some(l) = LIMITER.get() {
                if let Ok(mut l) = l.lock() {
                    l.forget_race(&key);
                    if unreached {
                        l.forget_hour();
                    }
                }
            }
        }
        return Err(crate::data::fetch_error(out.status.code(), &String::from_utf8_lossy(&out.stderr)));
    }
    crate::data::NET_FAILS.store(0, Ordering::SeqCst);
    let html = String::from_utf8_lossy(&out.stdout);
    parse(&html).ok_or_else(|| if crate::data::is_race_page(&html, ymd, venue, rno) { "直前情報がまだ出ていません" } else { crate::data::MAINTENANCE }.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 公式のページと同じ作りの、作った例(数字は作り物)。
    fn page(weather: bool, flying: bool) -> String {
        let boat = |n: u32, et: &str, tilt: &str, w: &str, adj: &str, parts: &str| {
            format!(
                r#"<tbody class="is-fs12 "><tr><td class="is-boatColor{n} is-fs14" rowspan="4">{n}</td><td rowspan="4"><a href="/x?toban=4000"><img src="/p.jpg"/></a></td><td class="is-fs18 is-fBold" rowspan="4"><a href="/x?toban=4000">選手　名</a></td><td rowspan="2">{w}kg</td><td rowspan="4">{et}</td><td rowspan="4">{tilt}</td><td rowspan="4">&nbsp;</td><td class="is-p5-5" rowspan="4"><ul class="labelGroup1">{parts}</ul></td><td>R</td><td>&nbsp;</td></tr><tr><td>進入</td><td>&nbsp;</td></tr><tr><td rowspan="2">{adj}</td><td>ST</td><td>&nbsp;</td></tr><tr><td>着順</td><td>&nbsp;</td></tr></tbody>"#
            )
        };
        let mut h = String::from("<table class=\"is-w748\"><thead></thead>");
        h += &boat(1, "6.80", "-0.5", "52.0", "0.0", "");
        h += &boat(2, "6.78", "0.0", "53.5", "0.5", r#"<li><span class="label4 is-type1">リング×２</span></li>"#);
        h += &boat(3, "6.75", "0.5", "51.0", "0.0", "");
        h += &boat(4, "6.79", "0.0", "54.0", "0.0", "");
        h += &boat(5, "6.77", "1.0", "52.5", "0.0", "");
        h += &boat(6, "6.81", "-0.5", "50.0", "0.0", "");
        h += "</table><table><thead><tr><th colspan=\"3\">スタート展示</th></tr></thead><tbody class=\"is-p10-0\">";
        for (i, t) in [".11", ".05", ".04", ".01", ".01", if flying { "F.04" } else { ".09" }].iter().enumerate() {
            h += &format!(r#"<tr><td><div class="table1_boatImage1"><span class="table1_boatImage1Number is-type{0}">{0}</span><span class="table1_boatImage1Line"></span><span class="table1_boatImage1Time">{1}</span></div></td></tr>"#, i + 1, t);
        }
        h += "</tbody></table>";
        if weather {
            h += r#"<div class="weather1"><p class="weather1_title">水面気象情報　7R時点</p><div class="weather1_body">
<div class="weather1_bodyUnit is-direction"><p class="weather1_bodyUnitImage is-direction4"></p><div class="weather1_bodyUnitLabel"><span class="weather1_bodyUnitLabelTitle">気温</span><span class="weather1_bodyUnitLabelData">7.5℃</span></div></div>
<div class="weather1_bodyUnit is-weather"><p class="weather1_bodyUnitImage is-weather2"></p><div class="weather1_bodyUnitLabel"><span class="weather1_bodyUnitLabelTitle">曇り</span></div></div>
<div class="weather1_bodyUnit is-wind"><div class="weather1_bodyUnitLabel"><span class="weather1_bodyUnitLabelTitle">風速</span><span class="weather1_bodyUnitLabelData">4m</span></div></div>
<div class="weather1_bodyUnit is-windDirection"><p class="weather1_bodyUnitImage is-wind12"></p></div>
<div class="weather1_bodyUnit is-waterTemperature"><div class="weather1_bodyUnitLabel"><span class="weather1_bodyUnitLabelTitle">水温</span><span class="weather1_bodyUnitLabelData">19.0℃</span></div></div>
<div class="weather1_bodyUnit is-wave"><div class="weather1_bodyUnitLabel"><span class="weather1_bodyUnitLabelTitle">波高</span><span class="weather1_bodyUnitLabelData">5cm</span></div></div>
</div></div>"#;
        }
        h
    }

    #[test]
    fn a_saved_before_info_reads_back_the_same() {
        let b = parse(&page(true, true)).unwrap();
        let back: BeforeInfo = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        assert_eq!(back, b);
    }

    #[test]
    fn reads_the_stabilizer_label() {
        assert!(!parse(&page(true, false)).unwrap().weather.stabilizer);
        let with = page(true, false) + "<div class=\"title16_titleLabels__add2020\"><span class=\"label2 is-type1\">安定板使用</span></div>";
        assert!(parse(&with).unwrap().weather.stabilizer);
    }

    #[test]
    fn reads_boats_start_exhibition_and_weather() {
        let b = parse(&page(true, true)).unwrap();
        assert_eq!(b.boats.len(), 6);
        assert_eq!(b.boats[0], BoatInfo { frame: 1, weight: Some(52.0), adj_weight: Some(0.0), et: Some(6.80), tilt: Some(-0.5), propeller: None, parts: vec![] });
        assert_eq!(b.boats[1].parts, vec!["リング×２".to_string()]);
        assert_eq!(b.boats[1].adj_weight, Some(0.5));
        assert_eq!(b.boats[4].tilt, Some(1.0));
        assert_eq!(b.start_exh.len(), 6);
        assert_eq!(b.start_exh[0], StartExh { boat: 1, course: 1, st: Some(0.11), flag: None });
        // フライングは負の ST で、F の印が付く
        assert_eq!(b.start_exh[5], StartExh { boat: 6, course: 6, st: Some(-0.04), flag: Some('F') });
        let w = &b.weather;
        assert_eq!((w.as_of_race, w.wind, w.wave, w.air_temp, w.water_temp), (Some(7), Some(4.0), Some(5.0), Some(7.5), Some(19.0)));
        assert_eq!((w.weather.as_deref(), w.wind_dir_code), (Some("曇り"), Some(12)));
    }

    /// 保存したページ(KM_PAGES のフォルダの下の beforeinfo_*.html.gz)を、読んだ結果の JSON で出す(Python の読み取りと突き合わせる確認用)。
    #[test]
    #[ignore = "dump for parity checks: KM_PAGES=<folder>"]
    fn dump_saved_pages() {
        use std::io::Read;
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("beforeinfo_") && n.ends_with("_late.html.gz")) {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        walk(std::path::Path::new(&std::env::var("KM_PAGES").unwrap()), &mut files);
        files.sort();
        for p in files {
            let mut s = String::new();
            flate2::read::GzDecoder::new(std::fs::File::open(&p).unwrap()).read_to_string(&mut s).unwrap();
            let name = format!("{}/{}", p.parent().unwrap().file_name().unwrap().to_string_lossy(), p.file_name().unwrap().to_string_lossy());
            match parse(&s) {
                Some(b) => println!("PAGE {name} {}", serde_json::to_string(&b).unwrap()),
                None => println!("PAGE {name} null"),
            }
        }
    }

    #[test]
    fn a_page_without_six_boats_is_not_read() {
        assert!(parse("<html>メンテナンス中</html>").is_none());
        assert!(parse(&page(true, false).replace("is-fs12 ", "x")).is_none());
        // 気象が載っていない(直前の更新の前)ページでも、艇は読める
        let b = parse(&page(false, false)).unwrap();
        assert_eq!(b.weather, Weather::default());
    }

    #[test]
    fn requests_look_like_a_browser_and_carry_nothing_personal() {
        let h = browser_headers("20261216", 3, 8);
        assert!(h[0].starts_with("User-Agent: Mozilla/5.0 (X11; Linux aarch64; rv:") && h[0].contains("Firefox/"));
        assert!(h.iter().any(|x| x.starts_with("Accept-Language: ja")));
        assert!(h.iter().any(|x| x == "Referer: https://www.boatrace.jp/owpc/pc/race/racelist?rno=8&jcd=03&hd=20261216"));
        assert!(h.iter().any(|x| x == "Sec-Fetch-Mode: navigate") && h.iter().any(|x| x == "Upgrade-Insecure-Requests: 1"));
        assert_eq!(url("20261216", 3, 8), "https://www.boatrace.jp/owpc/pc/race/beforeinfo?rno=8&jcd=03&hd=20261216");
    }

    #[test]
    fn the_limiter_spaces_out_and_caps_requests() {
        let t0 = Instant::now();
        let mut l = Limiter::new();
        assert!(l.allow(t0, "a").is_ok());
        // 続けては取れない(5 秒あける)
        assert!(l.allow(t0 + Duration::from_secs(2), "b").unwrap_err().contains("あと"));
        assert!(l.wait.is_some_and(|w| w <= MIN_GAP));
        assert!(l.allow(t0 + Duration::from_secs(6), "b").is_ok());
        // 同じレースは 60 秒あける
        assert!(l.allow(t0 + Duration::from_secs(20), "a").unwrap_err().contains("再取得できます"));
        assert!(l.wait.is_some_and(|w| w <= RACE_COOLDOWN));
        assert!(l.allow(t0 + Duration::from_secs(70), "a").is_ok());
        // 1 時間に 30 回まで(間隔と同じレースの制限は守ったうえで)
        let mut l = Limiter::new();
        let mut n = 0;
        for i in 0..100u64 {
            if l.allow(t0 + Duration::from_secs(10 * i), &format!("r{i}")).is_ok() {
                n += 1;
            }
        }
        assert_eq!(n, MAX_PER_HOUR);
        // 1 時間たてば、また取れる
        assert!(l.allow(t0 + Duration::from_secs(3700), "z").is_ok());
    }

    #[test]
    fn a_failed_connection_does_not_start_the_wait() {
        let mut l = Limiter::new();
        let t0 = Instant::now();
        assert!(l.allow(t0, "a").is_ok());
        // 通信そのものの失敗は、同じレースの再取得の待ちに数えない(間隔の 5 秒だけは守る)
        l.forget_race("a");
        assert!(l.allow(t0 + MIN_GAP, "a").is_ok());
        // 成功した取得は、待ちが付く
        assert!(l.allow(t0 + MIN_GAP * 2, "a").is_err());
    }

    #[test]
    fn a_page_before_the_exhibition_is_not_complete() {
        let mut info = parse(&page(true, false)).expect("page");
        assert!(info.complete());
        info.boats[2].et = None; // 展示の前は、展示タイムが空
        assert!(!info.complete());
    }
}
