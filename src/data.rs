//! Official files: download, lzh, program (B) and period stats (fan).
//! Layouts: https://www.boatrace.jp/owpc/pc/extra/data/layout.html
use regex::Regex;
use std::collections::HashMap;
use std::io::Read;
use unicode_normalization::UnicodeNormalization;

pub const VENUES: [&str; 24] = [
    "桐生", "戸田", "江戸川", "平和島", "多摩川", "浜名湖", "蒲郡", "常滑", "津", "三国", "びわこ", "住之江",
    "尼崎", "鳴門", "丸亀", "児島", "宮島", "徳山", "下関", "若松", "芦屋", "福岡", "唐津", "大村",
];

pub fn program_url(ymd: &str) -> String {
    format!("https://www1.mbrace.or.jp/od2/B/{}/b{}.lzh", &ymd[..6], &ymd[2..])
}
pub fn fan_url(name: &str) -> String {
    format!("https://www.boatrace.jp/static_extra/pc_static/download/data/kibetsu/{name}.lzh")
}
/// Period file in force on a date: January-June uses fan(Y-1)10, July-December fan(Y)04.
pub fn fan_for(ymd: &str) -> String {
    let y: i32 = ymd[..4].parse().unwrap_or(2026);
    let m: i32 = ymd[4..6].parse().unwrap_or(1);
    if m <= 6 { format!("fan{:02}10", (y - 1) % 100) } else { format!("fan{:02}04", y % 100) }
}

/// User-Agent sent with every download (a common desktop Firefox).
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux aarch64; rv:146.0) Gecko/20100101 Firefox/146.0";

/// Download with the system curl (installed on CardputerZero). Up to 8 MB, 45 s (the site can take 10 s to answer).
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let out = std::process::Command::new("curl")
        .args(["-sSfL", "--connect-timeout", "10", "--max-time", "45", "--retry", "1", "--max-filesize", "8388608", "-A", USER_AGENT, url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        // 通信そのものの失敗(名前を引けない、つながらない、時間切れなど)が続いた数。成功すると 0 に戻る
        if is_net_code(out.status.code()) {
            NET_FAILS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        return Err(fetch_error(out.status.code(), &String::from_utf8_lossy(&out.stderr)));
    }
    NET_FAILS.store(0, std::sync::atomic::Ordering::SeqCst);
    Ok(out.stdout)
}

/// curl の終了コードが、通信そのものの失敗(名前を引けない、つながらない、時間切れなど)か。
pub fn is_net_code(code: Option<i32>) -> bool {
    matches!(code, Some(6 | 7 | 28 | 35 | 52 | 55 | 56))
}

/// 続けて通信に失敗した回数(取得に成功すると 0)。
pub static NET_FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// HTTP 404 などで、ファイルがまだ(または、もう)ないときの文。
pub const NOT_PUBLISHED: &str = "まだ公開されていません";

/// What the screen says when curl fails (one line, 30 characters or fewer). The cause the person can act on comes
/// first: with Wi-Fi down curl only said "curl: (6) Could not resolve host", cut to 30 characters.
pub fn fetch_error(code: Option<i32>, stderr: &str) -> String {
    match code {
        // could not resolve the name / could not connect / network unreachable
        Some(5..=7) => "ネットにつながっていません。Wi-Fiを確かめてください".into(),
        Some(28) => "応答がありません。Wi-Fiを確かめてください".into(),
        Some(35 | 60) => "安全な接続ができません。時刻を確かめてください".into(),
        // HTTP 404 and the like: the file is not there yet
        Some(22) => NOT_PUBLISHED.into(),
        _ => stderr.trim().chars().take(30).collect(),
    }
}

/// The first file inside an lzh archive (raw bytes, CRC checked).
pub fn unlzh(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut rd = delharc::LhaDecodeReader::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    rd.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    rd.crc_check().map_err(|e| e.to_string())?;
    Ok(buf)
}

pub fn sjis(bytes: &[u8]) -> String {
    encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned()
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct Boat {
    pub toban: u32,
    pub name: String,
    pub age: f64,
    pub weight: f64,
    pub grade: String,
    pub nw: f64,
    pub n2: f64,
    pub lw: f64,
    pub l2: f64,
    pub motor2: f64,
    pub boat2: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Race {
    pub venue: u32,
    pub rno: u32,
    pub name: String,
    pub deadline: String,
    /// Day of the meeting (1 = first day), from the venue's header; 1 when missing.
    pub day: u32,
    /// Share of the boats in the venue's day program with a motor 2-rate of 0 (a sign of new motors).
    pub venue_zero: f64,
    pub boats: Vec<Option<Boat>>, // index 0..6 = frame 1..6
}

impl Race {
    pub fn complete(&self) -> bool {
        self.boats.len() == 6 && self.boats.iter().all(|b| b.is_some())
    }
}

/// Program file text (Shift_JIS decoded) -> races in file order.
pub fn parse_program(text: &str) -> Vec<Race> {
    let venue_re = Regex::new(r"^(\d\d)BBGN").unwrap();
    let race_re = Regex::new(r"^\s*(\d{1,2})R\s").unwrap();
    let day_re = Regex::new(r"^\s+第\s*(\d+)日\s").unwrap();
    let head_re = Regex::new(r"^\s*(\d{1,2})R\s+(.+?)\s+H\d+m\s+電話投票締切予定(\d{1,2}:\d{2})").unwrap();
    let boat_re = Regex::new(r"^([1-6]) (\d{4})(.+?)(\d{2})(\D{2})(\d{2})([AB][12])\s*(\d{1,2}\.\d{2})\s*(\d{1,3}\.\d{2})\s*(\d{1,2}\.\d{2})\s*(\d{1,3}\.\d{2})\s*(\d{1,3})\s+(\d{1,3}\.\d{2})\s*(\d{1,3})\s+(\d{1,3}\.\d{2})").unwrap();
    let mut out: Vec<Race> = vec![];
    let mut venue: Option<u32> = None;
    let mut day: Option<u32> = None;
    let mut cur: Option<usize> = None;
    for raw in text.split('\n') {
        let line: String = raw.trim_end_matches('\r').nfkc().collect();
        if let Some(m) = venue_re.captures(&line) {
            venue = m[1].parse().ok();
            day = None;
            cur = None;
            continue;
        }
        if venue.is_some() && day.is_none() {
            if let Some(m) = day_re.captures(&line) {
                day = m[1].parse().ok();
                continue;
            }
        }
        if let (Some(v), Some(m)) = (venue, race_re.captures(&line)) {
            let rno: u32 = m[1].parse().unwrap_or(0);
            let (name, deadline) = head_re
                .captures(&line)
                .map(|h| (h[2].trim().to_string(), h[3].to_string()))
                .unwrap_or_default();
            out.push(Race { venue: v, rno, name, deadline, day: day.unwrap_or(1), venue_zero: 0.0, boats: vec![None; 6] });
            cur = Some(out.len() - 1);
            continue;
        }
        if let (Some(i), Some(m)) = (cur, boat_re.captures(&line)) {
            let f = |k: usize| m[k].parse::<f64>().unwrap_or(0.0);
            let frame: usize = m[1].parse().unwrap_or(1);
            out[i].boats[frame - 1] = Some(Boat {
                toban: m[2].parse().unwrap_or(0),
                name: m[3].replace([' ', '\u{3000}'], ""),
                age: f(4),
                weight: f(6),
                grade: m[7].to_string(),
                nw: f(8),
                n2: f(9),
                lw: f(10),
                l2: f(11),
                motor2: f(13),
                boat2: f(15),
            });
        }
    }
    // the share of zero motor 2-rates over every boat of the venue's day
    let mut per: HashMap<u32, (f64, f64)> = HashMap::new();
    for r in &out {
        for b in r.boats.iter().flatten() {
            let e = per.entry(r.venue).or_insert((0.0, 0.0));
            e.0 += 1.0;
            if b.motor2 == 0.0 {
                e.1 += 1.0;
            }
        }
    }
    for r in out.iter_mut() {
        if let Some((n, z)) = per.get(&r.venue) {
            r.venue_zero = z / n;
        }
    }
    out
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct Course {
    pub n: Option<f64>,
    pub p2: Option<f64>,
    pub st: Option<f64>,
    pub srank: Option<f64>,
    pub w1: Option<f64>,
    pub w2: Option<f64>,
    pub w3: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Racer {
    pub avg_st: Option<f64>,          // lines of 92 bytes or more
    pub sex: Option<f64>,             // lines of 386 bytes or more (with per-course stats)
    pub ability: Option<f64>,         // this period's ability index (x100), same lines
    pub ability_prev: Option<f64>,    // the previous period's
    pub flying: f64,                  // flying starts in the period, all courses
    pub courses: Option<Vec<Course>>, // index 0..6 = course 1..6
}

fn num(b: &[u8], scale: f64) -> Option<f64> {
    let s = std::str::from_utf8(b).ok()?.trim();
    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
        s.parse::<f64>().ok().map(|v| v / scale)
    } else {
        None
    }
}

/// Period-stat file (raw Shift_JIS bytes). Byte offsets from the official layout.
pub fn parse_fan(raw: &[u8]) -> HashMap<u32, Racer> {
    let mut out = HashMap::new();
    for line in raw.split(|&c| c == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.len() < 92 || !line[..4].iter().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let toban: u32 = std::str::from_utf8(&line[..4]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let mut r = Racer { avg_st: num(&line[79..82], 100.0), ..Default::default() };
        if line.len() >= 386 {
            r.sex = num(&line[48..49], 1.0);
            r.ability = num(&line[170..174], 1.0);
            r.ability_prev = num(&line[166..170], 1.0);
            r.flying = (0..6).filter_map(|k| line.get(216 + 34 * k..(218 + 34 * k).min(line.len())).and_then(|b| num(b, 1.0))).sum();
            let mut cs = vec![];
            for k in 0..6 {
                let o = 82 + 13 * k; // n(3) p2(4) st(3) srank(3)
                let w = 198 + 34 * k; // 1st..6th (3 each) + F/L0/L1/K0/K1/S0/S1/S2 (2 each) = 34
                cs.push(Course {
                    n: num(&line[o..o + 3], 1.0),
                    p2: num(&line[o + 3..o + 7], 10.0),
                    st: num(&line[o + 7..o + 10], 100.0),
                    srank: num(&line[o + 10..o + 13], 100.0),
                    w1: num(&line[w..w + 3], 1.0),
                    w2: num(&line[w + 3..w + 6], 1.0),
                    w3: num(&line[w + 6..w + 9], 1.0),
                });
            }
            r.courses = Some(cs);
        }
        out.insert(toban, r);
    }
    out
}

pub fn results_url(ymd: &str) -> String {
    format!("https://www1.mbrace.or.jp/od2/K/{}/k{}.lzh", &ymd[..6], &ymd[2..])
}

/// Trifecta result of one race from the official result file (K).
#[derive(Clone, Debug, Default)]
pub struct RaceResult {
    pub combo: Option<[usize; 3]>, // boat indices 0..6 in finishing order
    pub yen: u32,                  // payout for 100 yen
    pub refund: Vec<usize>,        // boats whose bets are refunded (F, L, K)
    pub void: bool,                // trifecta pool void or race cancelled: every bet refunded
    /// From the same file: exhibition time and the course each boat actually ran from (index = boat 0..6), and the wind (m) and wave (cm) of the race.
    /// A boat that did not start (scratched) has none.
    pub et: [Option<f64>; 6],
    pub course: [Option<usize>; 6],
    pub wind: Option<f64>,
    pub wave: Option<f64>,
}

/// Result file text (Shift_JIS decoded) -> (venue, race) -> result.
pub fn parse_results(text: &str) -> HashMap<(u32, u32), RaceResult> {
    let venue_re = Regex::new(r"^(\d\d)KBGN").unwrap();
    let race_re = Regex::new(r"^\s+(\d{1,2})R\s+.+?\s+H\d+m").unwrap();
    let boat_re = Regex::new(r"^\s+(0[1-6]|[FLKS][0-9]?)\s+([1-6]) (\d{4})").unwrap();
    let tri_re = Regex::new(r"^3連単\s+([1-6])-([1-6])-([1-6])\s+(\d+)").unwrap();
    let wind_re = Regex::new(r"風\s*\S+\s+(\d+)m\s+波\s*(\d+)cm").unwrap();
    let et_re = Regex::new(r"\s(\d+)\s+(\d+)\s+(\d\.\d\d)\s+([1-6])\s+\S+").unwrap();
    let mut out = HashMap::new();
    let mut venue: Option<u32> = None;
    let mut cur: Option<(u32, u32)> = None;
    for raw in text.split('\n') {
        let line: String = raw.trim_end_matches('\r').nfkc().collect();
        if let Some(m) = venue_re.captures(&line) {
            venue = m[1].parse().ok();
            cur = None;
            continue;
        }
        if let (Some(v), Some(m)) = (venue, race_re.captures(&line)) {
            let k = (v, m[1].parse().unwrap_or(0));
            let mut r = RaceResult::default();
            if let Some(w) = wind_re.captures(&line) {
                r.wind = w[1].parse().ok();
                r.wave = w[2].parse().ok();
            }
            out.insert(k, r);
            cur = Some(k);
            continue;
        }
        let Some(k) = cur else { continue };
        let r = out.get_mut(&k).unwrap();
        if let Some(m) = boat_re.captures(&line) {
            let boat = m[2].parse::<usize>().unwrap_or(1) - 1;
            if matches!(m[1].chars().next(), Some('F' | 'L' | 'K')) {
                r.refund.push(boat);
            }
            // 展示タイムと進入(スタートしなかった艇には、ない)
            if let Some(e) = et_re.captures(&line) {
                r.et[boat] = e[3].parse().ok();
                r.course[boat] = e[4].parse().ok();
            }
            continue;
        }
        let t = line.trim();
        if let Some(m) = tri_re.captures(t) {
            let b = |i: usize| m[i].parse::<usize>().unwrap_or(1) - 1;
            r.combo = Some([b(1), b(2), b(3)]);
            r.yen = m[4].parse().unwrap_or(0);
        } else if (t.starts_with("3連単") && (t.contains("不成立") || t.contains("特払"))) || t.contains("レース不成立") {
            r.void = true;
        }
    }
    out
}

/// Daily table published with the app's GitHub releases: meeting grades and racer x venue counts.
pub const TABLE_URL: &str = "https://github.com/lafine1211/KyoteiMania/releases/download/data/kyoteimania-data.json.gz";

/// The table whose results end on `asof` (YYYYMMDD). The last week of them is kept next to the newest one,
/// for the predictions of past days.
pub fn table_url_for(asof: &str) -> String {
    format!("https://github.com/lafine1211/KyoteiMania/releases/download/data/kyoteimania-data-{asof}.json.gz")
}

/// One entry of the last 14 days: (day, venue, first day of the meeting, points, exhibition time).
pub type MeetingEntry = (String, u32, String, Option<f64>, Option<f64>);

#[derive(serde::Deserialize, Default, Clone)]
pub struct Table {
    /// Last day whose results are counted (YYYYMMDD).
    pub asof: String,
    /// "YYYYMMDD-JJ" -> SG, G1, G2, G3, Lady, Venus, Rookie, Takumi, Ippan.
    pub grades: HashMap<String, String>,
    /// racer -> [finishes, top 3, wins], all venues.
    pub a: HashMap<String, [u32; 3]>,
    /// "racer-venue" -> [finishes, top 3, wins].
    pub v: HashMap<String, [u32; 3]>,
    /// racer -> [[day, points], ...]: finishes of the last 90 days (1st 10, 2nd 8, 3rd 6, 4th 4, 5th 2, 6th 1).
    #[serde(default)]
    pub r: HashMap<String, Vec<(String, f64)>>,
    /// racer -> [[day, venue, first day of the meeting, points, exhibition time], ...]: entries of the last 14 days.
    #[serde(default)]
    pub s: HashMap<String, Vec<MeetingEntry>>,
    /// venue -> the last motor renewals (YYYYMMDD, newest last), counted from the programs.
    #[serde(default)]
    pub m: HashMap<String, Vec<String>>,
    /// racer -> days with a flying start (F) in the last 300 days.
    #[serde(default)]
    pub f: HashMap<String, Vec<String>>,
    /// The signal for the day after `asof` (see `Trend`). Missing, null or malformed: none.
    #[serde(default, deserialize_with = "lenient_trend")]
    pub trend: Option<Trend>,
    /// 「本日の的中の目安」の高め・低めの線(重みの版つき)。ない、null、壊れている: なし(同梱の線を使う)。
    #[serde(default, deserialize_with = "lenient_day_ref")]
    pub day_ref: Option<crate::model::RemoteRef>,
}

/// 黄色の★のレースの本線の回収率が、直近 7 日で直近 28 日を上回っているか(検証中の印。おすすめではない)。
/// `for_day` の日の分で、`on` なら日付の横に ↑ を出す。
#[derive(serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Trend {
    #[serde(rename = "for")]
    pub for_day: String,
    pub on: bool,
    #[serde(default)]
    pub r7: f64,
    #[serde(default)]
    pub r28: f64,
}

/// A malformed `day_ref` must not make the whole table unreadable either.
fn lenient_day_ref<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<crate::model::RemoteRef>, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

/// A malformed `trend` must not make the whole table unreadable.
fn lenient_trend<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Trend>, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

/// YYYYMMDD plus `n` days.
pub fn ymd_add(ymd: &str, n: i64) -> String {
    let (y, m, d) = (ymd[..4].parse::<i64>().unwrap_or(2000), ymd[4..6].parse::<i64>().unwrap_or(1), ymd[6..8].parse::<i64>().unwrap_or(1));
    // days from civil (Howard Hinnant), then back
    let yy = if m <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let z = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy + n;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}")
}

pub fn parse_table(gz: &[u8]) -> Result<Table, String> {
    let mut s = String::new();
    flate2::read::GzDecoder::new(gz).read_to_string(&mut s).map_err(|e| format!("table: {e}"))?;
    let t: Table = serde_json::from_str(&s).map_err(|e| format!("table: {e}"))?;
    if t.asof.len() != 8 {
        return Err("table: asof".into());
    }
    Ok(t)
}

impl Table {
    /// True when this table says the signal is on for `ymd`.
    pub fn trend_on(&self, ymd: &str) -> bool {
        self.trend.as_ref().map(|t| t.for_day == ymd && t.on).unwrap_or(false)
    }
    pub fn grade(&self, ymd: &str, venue: u32) -> &str {
        self.grades.get(&format!("{ymd}-{venue:02}")).map(|s| s.as_str()).unwrap_or("Ippan")
    }
    /// Affinity features (same as data/affinity_table.py feats in the research code).
    pub fn affinity(&self, toban: u32, venue: u32) -> [f64; 3] {
        let a = self.a.get(&toban.to_string()).copied().unwrap_or([0; 3]);
        let v = self.v.get(&format!("{toban}-{venue}")).copied().unwrap_or([0; 3]);
        let (an, at, aw) = (a[0] as f64, a[1] as f64, a[2] as f64);
        let (vn, vt, vw) = (v[0] as f64, v[1] as f64, v[2] as f64);
        let at3 = (at + 10.0 * 0.5) / (an + 10.0);
        let aw1 = (aw + 10.0 / 6.0) / (an + 10.0);
        let vt3 = (vt + 5.0 * at3) / (vn + 5.0);
        let vw1 = (vw + 5.0 * aw1) / (vn + 5.0);
        [(vt3 - at3) * 10.0, (vw1 - aw1) * 10.0, vn.min(60.0) / 10.0]
    }
    /// Motor renewal (same as data/x38.py feats in the research code): [within 60 days of the renewal,
    /// motor 2-rate / 10 x that, days since the renewal / 60 (0 when not)] for each motor 2-rate.
    pub fn renewal_feats(&self, ymd: &str, venue: u32, share: f64, motor2s: &[f64; 6]) -> [[f64; 3]; 6] {
        const FRESH: i64 = 60;
        let last = self.m.get(&venue.to_string()).and_then(|l| l.iter().rfind(|d| d.as_str() < ymd).cloned());
        let days_between = |a: &str, b: &str| -> i64 {
            // days from a to b (both YYYYMMDD), by stepping with ymd_add from a known gap
            let mut lo = 0i64;
            let mut hi = 4000i64;
            while lo < hi {
                let mid = (lo + hi) / 2;
                if ymd_add(a, mid).as_str() < b {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        let renewal = match &last {
            Some(l) if share >= 0.5 && days_between(l, ymd) > FRESH => Some(ymd.to_string()),
            None if share >= 0.5 => Some(ymd.to_string()),
            other => other.clone(),
        };
        let days = renewal.as_deref().map(|r| days_between(r, ymd));
        let fresh = days.is_some_and(|d| d <= FRESH);
        let f = if fresh { 1.0 } else { 0.0 };
        std::array::from_fn(|j| [f, motor2s[j] / 10.0 * f, if fresh { days.unwrap() as f64 / FRESH as f64 } else { 0.0 }])
    }

    /// Flying starts (same as data/x39.py feats_g1 in the research code): [F in the 180 days before the day (max 2) / 2,
    /// any F in those days].
    pub fn flying_feats(&self, ymd: &str, toban: u32) -> [f64; 2] {
        let lo = ymd_add(ymd, -180);
        let n = self.f.get(&toban.to_string()).map(|l| l.iter().filter(|d| d.as_str() >= lo.as_str() && d.as_str() < ymd).count()).unwrap_or(0);
        [n.min(2) as f64 / 2.0, if n > 0 { 1.0 } else { 0.0 }]
    }

    /// Recent and meeting form for the six boats (same as data/x37.py feats in the research code):
    /// [recent rate, recent starts, meeting rate, meeting starts, exhibition vs race, no exhibition].
    pub fn form(&self, ymd: &str, venue: u32, day: u32, tobans: &[u32; 6]) -> [[f64; 6]; 6] {
        const MEAN: f64 = 31.0 / 6.0;
        let lo = ymd_add(ymd, -90);
        let start = ymd_add(ymd, 1 - day as i64);
        let mut rows = [[0.0; 6]; 6];
        let mut ets: [Option<f64>; 6] = [None; 6];
        for (j, t) in tobans.iter().enumerate() {
            let key = t.to_string();
            let rr: Vec<f64> = self.r.get(&key).map(|l| l.iter().filter(|(d, _)| d.as_str() >= lo.as_str() && d.as_str() < ymd).map(|(_, p)| *p).collect()).unwrap_or_default();
            let ss: Vec<_> = self.s.get(&key).map(|l| l.iter().filter(|e| e.0.as_str() < ymd && e.1 == venue && e.2 == start).collect()).unwrap_or_default();
            let pp: Vec<f64> = ss.iter().filter_map(|e| e.3).collect();
            let ee: Vec<f64> = ss.iter().filter_map(|e| e.4).collect();
            let n = |v: &Vec<f64>| v.len() as f64;
            rows[j] = [
                (rr.iter().sum::<f64>() + 3.0 * MEAN) / (n(&rr) + 3.0) / 10.0,
                n(&rr).min(30.0) / 10.0,
                (pp.iter().sum::<f64>() + 2.0 * MEAN) / (n(&pp) + 2.0) / 10.0,
                n(&pp).min(10.0) / 10.0,
                0.0,
                0.0,
            ];
            if !ee.is_empty() {
                ets[j] = Some(ee.iter().sum::<f64>() / n(&ee));
            }
        }
        let have: Vec<f64> = ets.iter().flatten().copied().collect();
        for j in 0..6 {
            match ets[j] {
                Some(e) if have.len() >= 2 => rows[j][4] = (have.iter().sum::<f64>() / have.len() as f64 - e) * 10.0,
                _ => rows[j][5] = 1.0,
            }
        }
        rows
    }
}

#[cfg(test)]
mod fetch_error_tests {
    use super::fetch_error;

    #[test]
    fn a_dead_wifi_says_so_in_one_short_line() {
        for code in [5, 6, 7, 28] {
            let m = fetch_error(Some(code), "curl: (6) Could not resolve host: www1.mbrace.or.jp");
            assert!(m.contains("Wi-Fi"), "{code}: {m}");
            assert!(m.chars().count() <= 30, "{m}");
        }
        assert_eq!(fetch_error(Some(22), "curl: (22) The requested URL returned error: 404"), "まだ公開されていません");
        assert!(fetch_error(Some(60), "").contains("時刻"));
        assert_eq!(fetch_error(Some(3), "curl: (3) URL rejected: Bad hostname here"), "curl: (3) URL rejected: Bad ho");
    }
}

#[cfg(test)]
mod form_tests {
    use super::{ymd_add, Table};

    #[test]
    fn ymd_add_crosses_months_years_and_leap_days() {
        assert_eq!(ymd_add("20240301", -1), "20240229");
        assert_eq!(ymd_add("20251231", 1), "20260101");
        assert_eq!(ymd_add("20261201", -90), "20260902");
        assert_eq!(ymd_add("20240115", 0), "20240115");
    }

    #[test]
    fn form_counts_only_earlier_days_of_the_same_meeting() {
        let mut t = Table::default();
        t.r.insert("1111".into(), vec![("20261128".into(), 10.0), ("20261201".into(), 8.0)]);
        // day 3 of a meeting that started 20261129 at venue 24; one entry at another meeting is ignored
        t.s.insert(
            "1111".into(),
            vec![
                ("20261129".into(), 24, "20261129".into(), Some(10.0), Some(6.70)),
                ("20261130".into(), 24, "20261129".into(), None, Some(6.80)),
                ("20261126".into(), 12, "20261124".into(), Some(1.0), Some(6.90)),
            ],
        );
        t.s.insert("2222".into(), vec![("20261130".into(), 24, "20261129".into(), Some(6.0), Some(6.85))]);
        let f = t.form("20261201", 24, 3, &[1111, 2222, 3, 4, 5, 6]);
        let mean = 31.0 / 6.0;
        assert!((f[0][0] - (10.0 + 3.0 * mean) / 4.0 / 10.0).abs() < 1e-12);
        assert!((f[0][2] - (10.0 + 2.0 * mean) / 3.0 / 10.0).abs() < 1e-12);
        assert!((f[0][3] - 0.1).abs() < 1e-12);
        // exhibition: racer 1111 averages 6.75, 2222 6.85, race average 6.80
        assert!((f[0][4] - 0.5).abs() < 1e-9 && (f[1][4] + 0.5).abs() < 1e-9);
        assert_eq!((f[2][4], f[2][5]), (0.0, 1.0));
    }

    #[test]
    fn renewal_counts_days_from_the_last_renewal_before_the_day_or_the_day_itself() {
        let mut t = Table::default();
        t.m.insert("3".into(), vec!["20260101".into()]);
        let m2 = [0.0, 35.0, 0.0, 0.0, 0.0, 0.0];
        // 9 days after the renewal
        let f = t.renewal_feats("20260110", 3, 0.4, &m2);
        assert_eq!(f[1], [1.0, 3.5, 9.0 / 60.0]);
        // 60 days after: still fresh; 61 days: not
        assert_eq!(t.renewal_feats("20260302", 3, 0.1, &m2)[0][0], 1.0);
        assert_eq!(t.renewal_feats("20260303", 3, 0.1, &m2)[0], [0.0, 0.0, 0.0]);
        // half or more zero 2-rates within 60 days is the same renewal; later, a new one on the day itself
        assert_eq!(t.renewal_feats("20260201", 3, 0.6, &m2)[0][2], 31.0 / 60.0);
        assert_eq!(t.renewal_feats("20260401", 3, 0.6, &m2)[0], [1.0, 0.0, 0.0]);
        // a venue with no renewal on record
        assert_eq!(t.renewal_feats("20260401", 5, 0.2, &m2)[0], [0.0, 0.0, 0.0]);
        // flying starts: only the 180 days before the day count
        t.f.insert("1111".into(), vec!["20250801".into(), "20260105".into(), "20260301".into(), "20260410".into()]);
        assert_eq!(t.flying_feats("20260410", 1111), [1.0, 1.0]);
        assert_eq!(t.flying_feats("20260302", 1111), [1.0, 1.0]);
        assert_eq!(t.flying_feats("20260106", 1111), [1.0, 1.0]); // 20250801 is within the 180 days too
        assert_eq!(t.flying_feats("20260130", 1111), [0.5, 1.0]); // only 20260105
        assert_eq!(t.flying_feats("20260105", 9999), [0.0, 0.0]);
        // a renewal recorded on or after the day is not used before it
        t.m.insert("4".into(), vec!["20260410".into()]);
        assert_eq!(t.renewal_feats("20260409", 4, 0.0, &m2)[0], [0.0, 0.0, 0.0]);
    }
}

#[cfg(test)]
mod trend_tests {
    use super::*;

    fn table_gz(extra: &str) -> Vec<u8> {
        use std::io::Write;
        let body = format!(r#"{{"asof":"20261215","grades":{{}},"a":{{}},"v":{{}}{extra}}}"#);
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(body.as_bytes()).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn trend_field_absent_null_or_present() {
        // 古い表(項目なし)も null も、印なし
        let old = parse_table(&table_gz("")).unwrap();
        assert!(old.trend.is_none());
        assert!(!old.trend_on("20261216"));
        assert!(parse_table(&table_gz(r#","trend":null"#)).unwrap().trend.is_none());
        let on = parse_table(&table_gz(r#","trend":{"for":"20261216","on":true,"r7":0.9,"r28":0.7,"n7":30,"n28":110}"#)).unwrap();
        assert_eq!(on.trend.as_ref().unwrap().for_day, "20261216");
        assert!(on.trend_on("20261216"));
        assert!(!on.trend_on("20261217")); // 別の日の印は使わない
        let off = parse_table(&table_gz(r#","trend":{"for":"20261216","on":false,"r7":0.5,"r28":0.7}"#)).unwrap();
        assert!(!off.trend_on("20261216"));
        // 壊れた項目で、表全体を読めなくしない
        assert!(parse_table(&table_gz(r#","trend":"x""#)).unwrap().trend.is_none());
        // day_ref: 無い・null・壊れている・ある
        assert!(old.day_ref.is_none());
        assert!(parse_table(&table_gz(r#","day_ref":null"#)).unwrap().day_ref.is_none());
        assert!(parse_table(&table_gz(r#","day_ref":{"version":1}"#)).unwrap().day_ref.is_none());
        let with = parse_table(&table_gz(r#","day_ref":{"version":"w","version_b1":"b","all":{"lo":0.33,"hi":0.35},"yellow":{"lo":0.25,"hi":0.32},"note":"n"}"#)).unwrap();
        assert_eq!(with.day_ref.as_ref().unwrap().version, "w");
    }
}

#[cfg(test)]
mod result_direct_tests {
    use super::*;

    #[test]
    fn the_result_file_gives_exhibition_time_course_wind_and_wave() {
        let text = "24KBGN\n\n   1R       一般　　　　                 H1800m  晴　  風  南西　 3m  波　  2cm\n  着 艇 登番 　選　手　名　　ﾓｰﾀｰ ﾎﾞｰﾄ 展示 進入 ｽﾀｰﾄﾀｲﾐﾝｸ ﾚｰｽﾀｲﾑ 逃げ　　　\n-------------------------------------------------------------------------------\n  01  1 4705 吉　川　　勇　作 74   50  6.90   1    0.08     1.50.1\n  02  2 3742 宮　地　　秀　祈 65   43  6.92   2    0.17     1.51.6\n  03  4 5098 大　江　　　　純 58   56  6.86   3    0.20     1.51.9\n  04  3 3467 森　　　　弘　行 35   14  6.92   4    0.23     1.54.3\n  K0  5 4111 欠　場　　　　太 11   22\n  05  6 4222 山　田　　　　郎 12   33  6.95   5    0.25     1.55.0\n\n        単勝     1        100\n        3連単   1-2-4      680\n";
        let r = parse_results(text);
        let x = r.get(&(24, 1)).expect("1R");
        assert_eq!((x.wind, x.wave), (Some(3.0), Some(2.0)));
        assert_eq!(x.et, [Some(6.90), Some(6.92), Some(6.92), Some(6.86), None, Some(6.95)]);
        assert_eq!(x.course, [Some(1), Some(2), Some(4), Some(3), None, Some(5)]);
        assert_eq!(x.refund, vec![4], "欠場の艇の舟券は返還");
        assert_eq!(x.combo, Some([0, 1, 3]));
    }
}
