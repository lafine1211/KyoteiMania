//! 公式ファイルの取得、lzh の展開、番組表(B)、期別成績(fan)。
//! レイアウトは https://www.boatrace.jp/owpc/pc/extra/data/layout.html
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
/// ある日に使う期別成績のファイル。1〜6月は fan(Y-1)10、7〜12月は fan(Y)04。
pub fn fan_for(ymd: &str) -> String {
    let y: i32 = ymd[..4].parse().unwrap_or(2026);
    let m: i32 = ymd[4..6].parse().unwrap_or(1);
    if m <= 6 { format!("fan{:02}10", (y - 1) % 100) } else { format!("fan{:02}04", y % 100) }
}

/// ダウンロードのたびに送る User-Agent(よくあるデスクトップ版 Firefox)。
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux aarch64; rv:146.0) Gecko/20100101 Firefox/146.0";

/// システムの curl でダウンロードする(CardputerZero に入っている)。最大 8 MB、45 秒(サイトの応答に 10 秒かかることがある)。
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let out = std::process::Command::new("curl")
        .args(["-sSfL", "--connect-timeout", "10", "--max-time", "45", "--retry", "1", "--max-filesize", "8388608", "-A", USER_AGENT, url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        // 通信そのものの失敗(名前を引けない、つながらない、時間切れなど)が続いた数。成功すると 0 に戻る
        let net = is_net_code(out.status.code());
        LAST_NET_FAIL.with(|f| f.set(net));
        if net {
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

/// サイトに接続する前の失敗か(名前を引けない、つながらない)。時間切れは、curl の文で接続の前かを見分ける。
pub fn is_unreached(code: Option<i32>, stderr: &str) -> bool {
    match code {
        Some(6 | 7) => true,
        Some(28) => stderr.contains("Resolving timed out") || stderr.contains("Connection timed out") || stderr.contains("Failed to connect"),
        _ => false,
    }
}

thread_local! {
    /// このスレッドの直前の取得が、通信そのものの失敗で終わったか。
    static LAST_NET_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// このスレッドの直前の `fetch` の失敗が、通信そのものの失敗だったか(取り出すと false に戻す)。
pub fn take_net_fail() -> bool {
    LAST_NET_FAIL.with(|f| f.replace(false))
}

/// 続けて通信に失敗した回数(取得に成功すると 0)。
pub static NET_FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// HTTP 404 などで、ファイルがまだ(または、もう)ないときの文。
pub const NOT_PUBLISHED: &str = "まだ公開されていません";

/// curl が失敗したときに画面に出す文(1 行、30 文字以内)。利用者が自分で直せる原因を
/// 先に書く。Wi-Fi が切れていると curl は "curl: (6) Could not resolve host" としか言わず、30 文字で切れていた。
pub fn fetch_error(code: Option<i32>, stderr: &str) -> String {
    match code {
        // 名前を引けない、つながらない、ネットワークに届かない
        Some(5..=7) => "ネットにつながっていません。Wi-Fiを確かめてください".into(),
        Some(28) => "応答がありません。Wi-Fiを確かめてください".into(),
        Some(35 | 60) => "安全な接続ができません。時刻を確かめてください".into(),
        // HTTP 404 など。ファイルがまだない
        Some(22) => NOT_PUBLISHED.into(),
        _ => stderr.trim().chars().take(30).collect(),
    }
}

/// 公式のサイトがメンテナンスなどで、求めたものと違うページを返したときの文(30 文字以内)。
pub const MAINTENANCE: &str = "公式サイトがメンテナンス中かもしれません";

/// 返ってきたものが HTML か。lzh のはずのところに、メンテナンスなどのページが 200 で返ったときの見分けに使う。
pub fn looks_html(bytes: &[u8]) -> bool {
    bytes.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'<')
}

/// 公式のレースのページか(同じレースへのリンクがあるか)。メンテナンスのページにはない。
pub fn is_race_page(html: &str, ymd: &str, venue: u32, rno: u32) -> bool {
    html.contains(&format!("rno={rno}&amp;jcd={venue:02}&amp;hd={ymd}"))
}

/// lzh の中の最初のファイル(生のバイト列、CRC を確かめる)。
pub fn unlzh(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if looks_html(bytes) {
        return Err(MAINTENANCE.into());
    }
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
    /// 番組表の氏名(4 文字まで)。
    pub name: String,
    /// 期別成績の氏名(省略なし)と、女子か。期別成績にない選手は、空と None。
    pub full: String,
    pub female: Option<bool>,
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
    /// 開催の何日目か(1 = 初日)。場のヘッダーから読む。ないときは 1。
    pub day: u32,
    /// その日の場の番組で、モーター2連率が 0 の艇の割合(モーターが新しい目印)。
    pub venue_zero: f64,
    pub boats: Vec<Option<Boat>>, // 添字 0..6 = 1〜6 枠
}

impl Race {
    pub fn complete(&self) -> bool {
        self.boats.len() == 6 && self.boats.iter().all(|b| b.is_some())
    }
}

/// 番組表ファイルの文(Shift_JIS を復号したもの) → ファイルの順のレース。
pub fn parse_program(text: &str) -> Vec<Race> {
    let venue_re = Regex::new(r"^(\d\d)BBGN").unwrap();
    let race_re = Regex::new(r"^\s*(\d{1,2})R\s").unwrap();
    let day_re = Regex::new(r"^\s+第\s*(\d+)日\s").unwrap();
    let head_re = Regex::new(r"^\s*(\d{1,2})R\s+(.+?)\s+H\d+m\s+電話投票締切予定(\d{1,2}:\d{2})").unwrap();
    // モーター・ボートの番号と 2 連率は、桁の決まった欄。2 連率が 100.00 のときは番号とつながる(「60100.00」)ので、
    // 2 連率は 100.00 か 2 桁以下として読み、番号はその前の数字にする
    let boat_re = Regex::new(r"^([1-6]) (\d{4})(.+?)(\d{2})(\D{2})(\d{2})([AB][12])\s*(\d{1,2}\.\d{2})\s*(\d{1,3}\.\d{2})\s*(\d{1,2}\.\d{2})\s*(\d{1,3}\.\d{2})\s*(\d{1,3}?)\s*(100\.00|\d{1,2}\.\d{2})\s*(\d{1,3}?)\s*(100\.00|\d{1,2}\.\d{2})").unwrap();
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
                ..Default::default()
            });
        }
    }
    // その日の場の全艇のうち、モーター2連率が 0 の艇の割合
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
    pub name: String,                 // 字の間の空白は除く
    pub avg_st: Option<f64>,          // 92 バイト以上の行
    pub sex: Option<f64>,             // 386 バイト以上の行(コース別成績つき)
    pub ability: Option<f64>,         // 今期の能力指数(100 倍)、同じ行
    pub ability_prev: Option<f64>,    // 前期の能力指数
    pub flying: f64,                  // 期内のフライング数、全コース
    pub courses: Option<Vec<Course>>, // 添字 0..6 = 1〜6 コース
}

fn num(b: &[u8], scale: f64) -> Option<f64> {
    let s = std::str::from_utf8(b).ok()?.trim();
    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
        s.parse::<f64>().ok().map(|v| v / scale)
    } else {
        None
    }
}

/// 期別成績のファイル(Shift_JIS の生のバイト列)。バイト位置は公式のレイアウトによる。
pub fn parse_fan(raw: &[u8]) -> HashMap<u32, Racer> {
    let mut out = HashMap::new();
    for line in raw.split(|&c| c == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.len() < 92 || !line[..4].iter().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let toban: u32 = std::str::from_utf8(&line[..4]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let name = sjis(&line[4..20]).split_whitespace().collect::<String>();
        let mut r = Racer { name, avg_st: num(&line[79..82], 100.0), ..Default::default() };
        if line.len() >= 386 {
            r.sex = num(&line[48..49], 1.0);
            r.ability = num(&line[170..174], 1.0);
            r.ability_prev = num(&line[166..170], 1.0);
            r.flying = (0..6).filter_map(|k| line.get(216 + 34 * k..(218 + 34 * k).min(line.len())).and_then(|b| num(b, 1.0))).sum();
            let mut cs = vec![];
            for k in 0..6 {
                let o = 82 + 13 * k; // n(3) p2(4) st(3) srank(3)
                let w = 198 + 34 * k; // 1〜6着(各 3)+ F/L0/L1/K0/K1/S0/S1/S2(各 2)= 34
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

/// 公式の結果ファイル(K)にある 1 レースの3連単の結果。
#[derive(Clone, Debug, Default)]
pub struct RaceResult {
    pub combo: Option<[usize; 3]>, // 着順に並べた艇の添字 0..6
    pub yen: u32,                  // 100 円あたりの払戻
    pub refund: Vec<usize>,        // 返還になる艇(F、L、K)
    pub void: bool,                // 3連単が不成立、またはレース中止で、全部返還
    /// 同じファイルから、展示タイムと各艇が実際に走ったコース(添字 = 艇 0..6)、そのレースの風(m)と波(cm)。
    /// 出走しなかった(欠場の)艇はなし。
    pub et: [Option<f64>; 6],
    pub course: [Option<usize>; 6],
    pub wind: Option<f64>,
    pub wave: Option<f64>,
    /// 着(1〜6。完走しなかった艇はなし)、スタートのタイミング(秒)、決まり手。ゲームの出題に使う。
    pub rank: [Option<u8>; 6],
    pub st: [Option<f64>; 6],
    pub kim: String,
}

/// 結果ファイルの文(Shift_JIS を復号したもの) → (場, レース) → 結果。
pub fn parse_results(text: &str) -> HashMap<(u32, u32), RaceResult> {
    let venue_re = Regex::new(r"^(\d\d)KBGN").unwrap();
    let race_re = Regex::new(r"^\s+(\d{1,2})R\s+.+?\s+H\d+m").unwrap();
    let boat_re = Regex::new(r"^\s+(0[1-6]|[FLKS][0-9]?)\s+([1-6]) (\d{4})").unwrap();
    let tri_re = Regex::new(r"^3連単\s+([1-6])-([1-6])-([1-6])\s+(\d+)").unwrap();
    let wind_re = Regex::new(r"風\s*\S+\s+(\d+)m\s+波\s*(\d+)cm").unwrap();
    let et_re = Regex::new(r"\s(\d+)\s+(\d+)\s+(\d\.\d\d)\s+([1-6])\s+(\S+)").unwrap();
    let kim_re = Regex::new(r"レースタイム\s*(\S+)").unwrap();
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
            r.rank[boat] = m[1].parse().ok();
            // 展示タイムと進入(スタートしなかった艇には、ない)
            if let Some(e) = et_re.captures(&line) {
                r.et[boat] = e[3].parse().ok();
                r.course[boat] = e[4].parse().ok();
                r.st[boat] = e[5].parse().ok();
            }
            continue;
        }
        if let Some(m) = kim_re.captures(&line) {
            r.kim = m[1].to_string();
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

/// アプリの GitHub リリースで毎日公開する表。開催のグレードと、選手 × 場の回数。
pub const TABLE_URL: &str = "https://github.com/lafine1211/KyoteiMania/releases/download/data/kyoteimania-data.json.gz";

/// 結果が `asof`(YYYYMMDD)で終わる表。直近 1 週間ぶんを最新の表のほかに残しておき、
/// 過去の日の予想に使う。
pub fn table_url_for(asof: &str) -> String {
    format!("https://github.com/lafine1211/KyoteiMania/releases/download/data/kyoteimania-data-{asof}.json.gz")
}

/// 直近 14 日の 1 件。(日、場、開催の初日、得点、展示タイム)。
pub type MeetingEntry = (String, u32, String, Option<f64>, Option<f64>);

#[derive(serde::Deserialize, Default, Clone)]
pub struct Table {
    /// 結果を数えた最後の日(YYYYMMDD)。
    pub asof: String,
    /// "YYYYMMDD-JJ" → SG、G1、G2、G3、Lady、Venus、Rookie、Takumi、Ippan。
    pub grades: HashMap<String, String>,
    /// 選手 → [出走数、3着以内、1着]、全場。
    pub a: HashMap<String, [u32; 3]>,
    /// "racer-venue" → [出走数、3着以内、1着]。
    pub v: HashMap<String, [u32; 3]>,
    /// 選手 → [[日、得点], ...]。直近 90 日の着順(1着 10、2着 8、3着 6、4着 4、5着 2、6着 1)。
    #[serde(default)]
    pub r: HashMap<String, Vec<(String, f64)>>,
    /// 選手 → [[日、場、開催の初日、得点、展示タイム], ...]。直近 14 日の出走。
    #[serde(default)]
    pub s: HashMap<String, Vec<MeetingEntry>>,
    /// 場 → 直近のモーター交換(YYYYMMDD、新しいものが最後)。番組表から数える。
    #[serde(default)]
    pub m: HashMap<String, Vec<String>>,
    /// 選手 → 直近 300 日でフライング(F)のあった日。
    #[serde(default)]
    pub f: HashMap<String, Vec<String>>,
    /// 終わったレースの直前情報(締切前に公表された値): "YYYYMMDD-場-R" → 風・波・スタート展示の進入。直近の数日ぶん。
    /// 古い表にはない。壊れた項目は読み飛ばす。
    #[serde(default, deserialize_with = "lenient_pv")]
    pub pv: HashMap<String, PreView>,
}

/// 終わったレースの直前情報: 風(m)、波(cm)、艇ごとのスタート展示の進入(1〜6。0 は分からない)、風向の番号、
/// 艇ごとのチルト、交換した部品の数、大きな部品を替えたか、新品のプロペラか。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PreView {
    pub wind: Option<f64>,
    pub wave: Option<f64>,
    pub course: [u8; 6],
    pub wdir: Option<u32>,
    pub tilt: [Option<f64>; 6],
    pub nparts: [u8; 6],
    pub major: [bool; 6],
    pub newprop: [bool; 6],
}

/// 6 桁の数字の並び("012000" など)。各桁が `max` 以下でなければ None。
fn digits6(v: &serde_json::Value, max: u8) -> Option<[u8; 6]> {
    let s = v.as_str().filter(|s| s.len() == 6)?;
    let mut out = [0u8; 6];
    for (j, b) in s.bytes().enumerate() {
        let d = b.checked_sub(b'0').filter(|&d| d <= max)?;
        out[j] = d;
    }
    Some(out)
}

/// `pv` は [風, 波, "進入 6 桁", 風向, [チルト × 6], "部品の数 6 桁", "大きな部品 6 桁", "新品のプロペラ 6 桁"] の並び。
/// 形の違う項目(古い 3 つの並びを含む)は捨て、表は読めるままにする。
fn lenient_pv<'de, D: serde::Deserializer<'de>>(d: D) -> Result<HashMap<String, PreView>, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    let mut out = HashMap::new();
    if let Some(m) = v.as_object() {
        for (k, x) in m {
            let Some(a) = x.as_array().filter(|a| a.len() == 8) else { continue };
            let (Some(course), Some(nparts), Some(major), Some(prop)) = (digits6(&a[2], 6), digits6(&a[5], 9), digits6(&a[6], 1), digits6(&a[7], 1)) else { continue };
            let Some(tl) = a[4].as_array().filter(|t| t.len() == 6) else { continue };
            let tilt: [Option<f64>; 6] = std::array::from_fn(|j| tl[j].as_f64());
            let wdir = a[3].as_u64().map(|w| w as u32);
            out.insert(k.clone(), PreView { wind: a[0].as_f64(), wave: a[1].as_f64(), course, wdir, tilt, nparts, major: major.map(|m| m == 1), newprop: prop.map(|m| m == 1) });
        }
    }
    Ok(out)
}

/// YYYYMMDD の `n` 日後。
pub fn ymd_add(ymd: &str, n: i64) -> String {
    let (y, m, d) = (ymd[..4].parse::<i64>().unwrap_or(2000), ymd[4..6].parse::<i64>().unwrap_or(1), ymd[6..8].parse::<i64>().unwrap_or(1));
    // days from civil(Howard Hinnant の方法)で日数にして、また日付に戻す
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
    pub fn grade(&self, ymd: &str, venue: u32) -> &str {
        self.grades.get(&format!("{ymd}-{venue:02}")).map(|s| s.as_str()).unwrap_or("Ippan")
    }
    /// 選手と場の相性の項目。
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
    /// モーター交換の項目。モーター2連率ごとに [交換から 60 日以内か、
    /// モーター2連率 / 10 × それ、交換からの日数 / 60(60 日以内でなければ 0)]。
    pub fn renewal_feats(&self, ymd: &str, venue: u32, share: f64, motor2s: &[f64; 6]) -> [[f64; 3]; 6] {
        const FRESH: i64 = 60;
        let last = self.m.get(&venue.to_string()).and_then(|l| l.iter().rfind(|d| d.as_str() < ymd).cloned());
        let days_between = |a: &str, b: &str| -> i64 {
            // a から b までの日数(どちらも YYYYMMDD)。ymd_add で既知の差から刻んで求める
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

    /// フライングの項目。[その日の前 180 日の F の数(最大 2)/ 2、
    /// その期間に F があったか]。
    pub fn flying_feats(&self, ymd: &str, toban: u32) -> [f64; 2] {
        let lo = ymd_add(ymd, -180);
        let n = self.f.get(&toban.to_string()).map(|l| l.iter().filter(|d| d.as_str() >= lo.as_str() && d.as_str() < ymd).count()).unwrap_or(0);
        [n.min(2) as f64 / 2.0, if n > 0 { 1.0 } else { 0.0 }]
    }

    /// 6 艇の直近と今開催の成績。
    /// [直近の率、直近の出走数、今開催の率、今開催の出走数、展示とレースの差、展示なし]。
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
mod program_tests {
    use super::parse_program;

    /// 2 連率が 100.00 で番号とつながった行も読む。
    #[test]
    fn a_two_rate_of_100_joined_to_the_number_is_read() {
        let text = [
            "09BBGN",
            "   第 3日          ２０２６年１２月２１日",
            " ９Ｒ  予選特賞　　          Ｈ１８００ｍ  電話投票締切予定１４：３０ ",
            "1 5190大月遊雅25東京51B1 4.25 17.19 4.44 22.22 52 60.00 34 55.56 5 52          ",
            "2 4852川原祐明31香川51A1 6.71 50.43 6.69 48.72 53 33.33 60100.00 1441         3",
            "3 3661柳瀬興志57山口59A2 5.07 31.09 3.17 16.67 38  0.00 29 11.11 4 46         4",
            "4 5440薗頭　心21兵庫47B2 1.98  5.32 0.00  0.00 76  0.00 50 22.22 6 6          2",
            "5 4294古賀繁輝40佐賀59A1 7.00 56.67 6.52 51.72 49 44.44 17 60.00 4 14         5",
            "6 4815伏島祐介36東京54B1 4.96 31.91 6.32 52.00 51 28.57 16100.00 223          1",
        ]
        .join("\n");
        let races = parse_program(&text);
        assert_eq!(races.len(), 1);
        let r = &races[0];
        assert!(r.complete(), "{:?}", r.boats.iter().map(|b| b.is_some()).collect::<Vec<_>>());
        let b = |j: usize| r.boats[j].as_ref().unwrap();
        assert_eq!((b(1).toban, b(1).motor2, b(1).boat2), (4852, 33.33, 100.0));
        assert_eq!((b(5).motor2, b(5).boat2), (28.57, 100.0));
        assert_eq!((b(0).motor2, b(0).boat2, b(0).nw), (60.0, 55.56, 4.25));
        assert_eq!((b(2).motor2, b(2).boat2), (0.0, 11.11));
        assert_eq!(b(3).name, "薗頭心");
    }
}

#[cfg(test)]
mod fetch_error_tests {
    use super::fetch_error;

    #[test]
    fn only_failures_before_the_connection_are_unreached() {
        use super::is_unreached;
        assert!(is_unreached(Some(6), "") && is_unreached(Some(7), ""));
        assert!(is_unreached(Some(28), "curl: (28) Resolving timed out after 10001 milliseconds"));
        assert!(is_unreached(Some(28), "curl: (28) Connection timed out after 10002 milliseconds"));
        assert!(!is_unreached(Some(28), "curl: (28) Operation timed out after 25001 milliseconds with 0 bytes received"));
        assert!(!is_unreached(Some(56), "") && !is_unreached(Some(22), ""));
    }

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
        // 場 24 で 20261129 に始まった開催の 3 日目。別の開催の 1 件は無視する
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
        // 展示は、選手 1111 の平均が 6.75、2222 が 6.85、レースの平均が 6.80
        assert!((f[0][4] - 0.5).abs() < 1e-9 && (f[1][4] + 0.5).abs() < 1e-9);
        assert_eq!((f[2][4], f[2][5]), (0.0, 1.0));
    }

    #[test]
    fn renewal_counts_days_from_the_last_renewal_before_the_day_or_the_day_itself() {
        let mut t = Table::default();
        t.m.insert("3".into(), vec!["20260101".into()]);
        let m2 = [0.0, 35.0, 0.0, 0.0, 0.0, 0.0];
        // 交換の 9 日後
        let f = t.renewal_feats("20260110", 3, 0.4, &m2);
        assert_eq!(f[1], [1.0, 3.5, 9.0 / 60.0]);
        // 60 日後はまだ新しい。61 日後は新しくない
        assert_eq!(t.renewal_feats("20260302", 3, 0.1, &m2)[0][0], 1.0);
        assert_eq!(t.renewal_feats("20260303", 3, 0.1, &m2)[0], [0.0, 0.0, 0.0]);
        // 60 日以内に 2連率 0 が半数以上なら同じ交換。それより後なら、その日自体が新しい交換
        assert_eq!(t.renewal_feats("20260201", 3, 0.6, &m2)[0][2], 31.0 / 60.0);
        assert_eq!(t.renewal_feats("20260401", 3, 0.6, &m2)[0], [1.0, 0.0, 0.0]);
        // 交換の記録がない場
        assert_eq!(t.renewal_feats("20260401", 5, 0.2, &m2)[0], [0.0, 0.0, 0.0]);
        // フライング。その日の前 180 日だけ数える
        t.f.insert("1111".into(), vec!["20250801".into(), "20260105".into(), "20260301".into(), "20260410".into()]);
        assert_eq!(t.flying_feats("20260410", 1111), [1.0, 1.0]);
        assert_eq!(t.flying_feats("20260302", 1111), [1.0, 1.0]);
        assert_eq!(t.flying_feats("20260106", 1111), [1.0, 1.0]); // 20250801 も 180 日以内
        assert_eq!(t.flying_feats("20260130", 1111), [0.5, 1.0]); // 20260105 だけ
        assert_eq!(t.flying_feats("20260105", 9999), [0.0, 0.0]);
        // その日以後に記録された交換は、それより前には使わない
        t.m.insert("4".into(), vec!["20260410".into()]);
        assert_eq!(t.renewal_feats("20260409", 4, 0.0, &m2)[0], [0.0, 0.0, 0.0]);
    }
}

#[cfg(test)]
mod table_field_tests {
    use super::*;

    fn table_gz(extra: &str) -> Vec<u8> {
        use std::io::Write;
        let body = format!(r#"{{"asof":"20261215","grades":{{}},"a":{{}},"v":{{}}{extra}}}"#);
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(body.as_bytes()).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn retired_fields_are_skipped_and_pv_is_read() {
        // 古い表(項目なし)も、日付の横の印の項目(廃止)がある表も、読める
        let old = parse_table(&table_gz("")).unwrap();
        assert!(parse_table(&table_gz(r#","trend":{"for":"20261216","on":true,"r7":0.9,"r28":0.7}"#)).is_ok());
        assert!(parse_table(&table_gz(r#","trend":"x""#)).is_ok());
        // pv(終わったレースの直前情報): 無い・壊れた項目は読み飛ばす・ある
        assert!(old.pv.is_empty());
        let t = parse_table(&table_gz(
            r#","pv":{"20261215-3-9":[3,2,"124305",13,[-0.5,0,null,0.5,1,3],"210000","100000","001000"],"old":[3,2,"124305"],"x":[1,2,"1234567",5,[0,0,0,0,0,0],"000000","000000","000000"],"y":"z","z":[null,null,"123456",null,[null,null,null,null,null,null],"000000","000000","000000"]}"#,
        ))
        .unwrap();
        let want = PreView {
            wind: Some(3.0),
            wave: Some(2.0),
            course: [1, 2, 4, 3, 0, 5],
            wdir: Some(13),
            tilt: [Some(-0.5), Some(0.0), None, Some(0.5), Some(1.0), Some(3.0)],
            nparts: [2, 1, 0, 0, 0, 0],
            major: [true, false, false, false, false, false],
            newprop: [false, false, true, false, false, false],
        };
        assert_eq!(t.pv.get("20261215-3-9"), Some(&want));
        assert_eq!(t.pv.get("z"), Some(&PreView { course: [1, 2, 3, 4, 5, 6], ..Default::default() }));
        assert_eq!(t.pv.len(), 2, "古い 3 つの並びと、形の違う項目は読み飛ばす");
        assert!(parse_table(&table_gz(r#","pv":"broken""#)).unwrap().pv.is_empty());
        // day_ref(廃止した目安の線)は、どんな形でも読み飛ばす
        for v in ["null", r#"{"version":1}"#, r#"{"version":"w","all":{"lo":0.33,"hi":0.35}}"#] {
            assert!(parse_table(&table_gz(&format!(r#","day_ref":{v}"#))).is_ok());
        }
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
        assert_eq!(x.rank, [Some(1), Some(2), Some(4), Some(3), None, Some(5)]);
        assert_eq!((x.st[0], x.st[4], x.kim.as_str()), (Some(0.08), None, "逃げ"));
    }
}

#[cfg(test)]
mod maintenance_tests {
    use super::{is_race_page, looks_html, unlzh, MAINTENANCE};

    #[test]
    fn a_page_where_an_lzh_should_be_reads_as_maintenance() {
        let page = b"\n  <!DOCTYPE html><html><body>\xe3\x83\xa1\xe3\x83\xb3\xe3\x83\x86\xe3\x83\x8a\xe3\x83\xb3\xe3\x82\xb9\xe4\xb8\xad</body></html>";
        assert!(looks_html(page));
        assert_eq!(unlzh(page).unwrap_err(), MAINTENANCE);
        // lzh の先頭(ヘッダの大きさと -lh5-)は HTML とみなさない
        assert!(!looks_html(b"!\xe1-lh5-\x00\x00"));
        assert!(MAINTENANCE.chars().count() <= 30);
    }

    #[test]
    fn a_race_page_links_to_the_same_race() {
        let html = r#"<a href="/owpc/pc/race/odds3t?rno=5&amp;jcd=01&amp;hd=20261222">3連単</a>"#;
        assert!(is_race_page(html, "20261222", 1, 5));
        assert!(!is_race_page(html, "20261222", 1, 6));
        assert!(!is_race_page("<html><body>メンテナンス中</body></html>", "20261222", 1, 5));
    }
}

#[cfg(test)]
mod racer_name_tests {
    use super::*;

    #[test]
    fn the_period_file_gives_the_full_name_and_the_sex() {
        let mut line = vec![b' '; 420];
        line[..4].copy_from_slice(b"4999");
        let (name, _, _) = encoding_rs::SHIFT_JIS.encode("競艇\u{3000}\u{3000}花子郎\u{3000}");
        line[4..20].copy_from_slice(&name);
        line[48] = b'2';
        let r = parse_fan(&line).remove(&4999).unwrap();
        assert_eq!((r.name.as_str(), r.sex), ("競艇花子郎", Some(2.0)));
    }
}
