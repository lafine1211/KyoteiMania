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
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux aarch64; rv:146.0) Gecko/20100101 Firefox/146.0";

/// Download with the system curl (installed on CardputerZero). Up to 8 MB, 45 s (the site can take 10 s to answer).
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let out = std::process::Command::new("curl")
        .args(["-sSfL", "--connect-timeout", "10", "--max-time", "45", "--retry", "1", "--max-filesize", "8388608", "-A", USER_AGENT, url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        // 通信そのものの失敗(名前を引けない、つながらない、時間切れなど)が続いた数。成功すると 0 に戻る
        if matches!(out.status.code(), Some(6 | 7 | 28 | 35 | 52 | 55 | 56)) {
            NET_FAILS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        return Err(fetch_error(out.status.code(), &String::from_utf8_lossy(&out.stderr)));
    }
    NET_FAILS.store(0, std::sync::atomic::Ordering::SeqCst);
    Ok(out.stdout)
}

/// 続けて通信に失敗した回数(取得に成功すると 0)。
pub static NET_FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What the screen says when curl fails (one line, 30 characters or fewer). The cause the person can act on comes
/// first: with Wi-Fi down curl only said "curl: (6) Could not resolve host", cut to 30 characters.
pub fn fetch_error(code: Option<i32>, stderr: &str) -> String {
    match code {
        // could not resolve the name / could not connect / network unreachable
        Some(5..=7) => "ネットにつながっていません。Wi-Fiを確かめてください".into(),
        Some(28) => "応答がありません。Wi-Fiを確かめてください".into(),
        Some(35 | 60) => "安全な接続ができません。時刻を確かめてください".into(),
        // HTTP 404 and the like: the file is not there yet
        Some(22) => "まだ公開されていません".into(),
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
    let head_re = Regex::new(r"^\s*(\d{1,2})R\s+(.+?)\s+H\d+m\s+電話投票締切予定(\d{1,2}:\d{2})").unwrap();
    let boat_re = Regex::new(r"^([1-6]) (\d{4})(.+?)(\d{2})(\D{2})(\d{2})([AB][12])\s*(\d{1,2}\.\d{2})\s*(\d{1,3}\.\d{2})\s*(\d{1,2}\.\d{2})\s*(\d{1,3}\.\d{2})\s*(\d{1,3})\s+(\d{1,3}\.\d{2})\s*(\d{1,3})\s+(\d{1,3}\.\d{2})").unwrap();
    let mut out: Vec<Race> = vec![];
    let mut venue: Option<u32> = None;
    let mut cur: Option<usize> = None;
    for raw in text.split('\n') {
        let line: String = raw.trim_end_matches('\r').nfkc().collect();
        if let Some(m) = venue_re.captures(&line) {
            venue = m[1].parse().ok();
            cur = None;
            continue;
        }
        if let (Some(v), Some(m)) = (venue, race_re.captures(&line)) {
            let rno: u32 = m[1].parse().unwrap_or(0);
            let (name, deadline) = head_re
                .captures(&line)
                .map(|h| (h[2].trim().to_string(), h[3].to_string()))
                .unwrap_or_default();
            out.push(Race { venue: v, rno, name, deadline, boats: vec![None; 6] });
            cur = Some(out.len() - 1);
            continue;
        }
        if let (Some(i), Some(m)) = (cur, boat_re.captures(&line)) {
            let f = |k: usize| m[k].parse::<f64>().unwrap_or(0.0);
            let frame: usize = m[1].parse().unwrap_or(1);
            out[i].boats[frame - 1] = Some(Boat {
                toban: m[2].parse().unwrap_or(0),
                name: m[3].replace(' ', "").replace('\u{3000}', ""),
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
}

/// Result file text (Shift_JIS decoded) -> (venue, race) -> result.
pub fn parse_results(text: &str) -> HashMap<(u32, u32), RaceResult> {
    let venue_re = Regex::new(r"^(\d\d)KBGN").unwrap();
    let race_re = Regex::new(r"^\s+(\d{1,2})R\s+.+?\s+H\d+m").unwrap();
    let boat_re = Regex::new(r"^\s+(0[1-6]|[FLKS][0-9]?)\s+([1-6]) (\d{4})").unwrap();
    let tri_re = Regex::new(r"^3連単\s+([1-6])-([1-6])-([1-6])\s+(\d+)").unwrap();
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
            out.insert(k, RaceResult::default());
            cur = Some(k);
            continue;
        }
        let Some(k) = cur else { continue };
        let r = out.get_mut(&k).unwrap();
        if let Some(m) = boat_re.captures(&line) {
            if matches!(m[1].chars().next(), Some('F' | 'L' | 'K')) {
                r.refund.push(m[2].parse::<usize>().unwrap_or(1) - 1);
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
