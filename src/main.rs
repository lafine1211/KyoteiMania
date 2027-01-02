//! KyoteiMania: CardputerZero 向けの前日 3 連単予想。
//!
//! 各端末が公式の番組表(B)と期別成績(fan)のファイルを自分でダウンロードし、
//! 予想は端末内で計算する。公式のデータは再配布しない。投票機能はない。

mod anthy;
mod before;
mod bgm;
mod board;
mod deadline;
mod dev;
mod engine;
mod sim;
mod data;
mod macros;
mod model;
mod name_input;
mod notify;
mod odds;
mod quiz;
mod romaji;
mod start_game;
mod theme;
mod title;
mod ui;

use data::{Race, Racer};
use model::{Params, Prediction};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ui::*;

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

// ---------- 日ごとのデータ ----------

#[derive(Clone)]
struct Item {
    race: Race,
    pred: Option<Prediction>,
    /// 節のグレード(表の値。表がなければ Ippan)。マクロの条件に使う。
    grade: String,
    /// 各艇の平均 ST(期別成績。なければ 0.165)。展開シミュレータの入力。
    avg_st: [f64; 6],
    /// 前日までの特徴(直前版の予想で、展示のあとの特徴を足すために持つ)。
    x: Option<[[f64; model::NF]; 6]>,
    /// 直前情報を取ったレースの値(マクロの直前情報の項目に使う)。
    late: Option<macros::Late>,
    /// 安定板を使うレースで外した、黄色の★の数(外していなければ 0)。安定板でなくなったら戻す。
    yellow_off: u8,
}

#[derive(Default)]
#[allow(dead_code)]
struct Day {
    ymd: String,
    prog: Vec<u8>,      // 番組表のファイル。新しい表が届いたときに作り直すため残す
    table_asof: String, // 予想に使った表(""は表なし)
    items: Vec<Item>,
    results: Option<HashMap<(u32, u32), data::RaceResult>>,
}

#[derive(Default)]
struct Store {
    days: HashMap<String, Day>,
    message: String,
    tries: HashMap<String, (u32, Option<Instant>)>, // ymd -> (今日の失敗回数, 最後に試した時刻)
    view: String,                                   // 画面に出している日(YYYYMMDD)。画面側で設定する
    before: HashMap<String, BeforeState>,           // 直前情報(レースのキー → 取得の状態)
    deadlines: HashMap<(String, u32), Vec<String>>, // 公式の最新の締切予定時刻((日付, 場) → 1R から順に)
    pv: HashMap<String, data::PreView>,             // 終わったレースの直前情報(配信の表から。レースのキー → 値)
    odds: HashMap<String, OddsState>,               // 買う直前に読んだ 3 連単オッズ(レースのキー → 状態)。ファイルには残さない
}

/// 詳細の画面で O を押して読んだ 3 連単オッズ。アプリが動いている間だけ持つ(保存しない)。
#[derive(Default, Clone)]
struct OddsState {
    odds: Option<Vec<Option<f64>>>,
    at: String, // 読んだ時刻(HH:MM)
    pending: bool,
    err: Option<String>,
}

/// あるレースの直前情報の取得の状態。再取得が断られたときは、前に取れた内容を残して、断りの文だけを変える。
#[derive(Default)]
struct BeforeState {
    info: Option<before::BeforeInfo>,
    at: Option<Instant>,
    pending: bool,
    note: Option<String>,
    /// 取得が終わった回数(再取得が終わったかを見分ける)。
    seq: u32,
    /// 間隔の待ちで再取得を断られたとき、いつ取れるようになるか(画面が、あと何秒かを数える)。
    wait_until: Option<Instant>,
}

/// 展開シミュレータの画面: 見ているレースと、その入力・表示の状態。
struct SimCtx {
    key: String, // 直前情報のキー(日付-場-レース)
    ymd: String,
    venue: u32,
    rno: u32,
    vname: String,
    /// このレースのモデルの予想(「もし」の 2着・3着の強さの元)
    pred: Option<model::Prediction>,
    /// 前日までの特徴(展示のあとの情報が取れたら、直前版の予想を出し直す)
    x: Option<[[f64; model::NF]; 6]>,
    sess: sim::Session,
    /// 場面を替えたときの、舟が動く 0.6 秒の始まり。
    from_stage: usize,
    moved_at: Instant,
}

impl SimCtx {
    fn go(&mut self, stage: usize) {
        self.from_stage = self.sess.stage;
        self.moved_at = Instant::now();
        self.sess.stage = stage;
    }
}

/// 直前情報を取る依頼(日付、場、レース番号)。画面のキーが入れ、取得の側(loader)が 1 件ずつ取る。
static BEFORE_REQ: Mutex<Option<(String, u32, u32)>> = Mutex::new(None);
/// 3 連単オッズを読む依頼(日付, 場, R)。詳細の画面で O を押したときだけ。
static ODDS_REQ: Mutex<Option<(String, u32, u32)>> = Mutex::new(None);

/// さかのぼって開ける日数。今日から 1 週間前まで。
const PAST_DAYS: i64 = 7;

/// 設定「キャッシュをSDに残す」。しない(既定)なら、取得したファイルは /dev/shm(再起動で消える)に置く。
static CACHE_SD: AtomicBool = AtomicBool::new(false);
/// 設定「通信に失敗が続いたら Wi-Fi をつなぎ直す」。既定はしない。
static WIFI_RESET: AtomicBool = AtomicBool::new(false);
/// 設定「画面を暗くするまで」の秒数。0 は暗くしない。既定は 30 秒。
static SLEEP_SECS: AtomicU32 = AtomicU32::new(30);
/// 選べる秒数(0 は「しない」)。
const SLEEP_CHOICES: [u32; 6] = [15, 30, 60, 90, 120, 0];

/// 画面を暗くするまでの時間。`None` は暗くしない。
fn sleep_after() -> Option<Duration> {
    match SLEEP_SECS.load(Ordering::SeqCst) {
        0 => None,
        s => Some(Duration::from_secs(s as u64)),
    }
}

/// 選べる秒数のうち、いまの値から `dir`(1 か -1)だけ進めたもの。端では反対の端へ回る。
fn next_sleep(cur: u32, dir: i32) -> u32 {
    let i = SLEEP_CHOICES.iter().position(|&s| s == cur).unwrap_or(1) as i32;
    SLEEP_CHOICES[(i + dir).rem_euclid(SLEEP_CHOICES.len() as i32) as usize]
}

fn sleep_label(s: u32) -> String {
    if s == 0 { "しない".into() } else { format!("{s}秒") }
}
/// 消音と、音量の番号(VOLUMES)。次の起動でも、そのまま使う。
static MUTED: AtomicBool = AtomicBool::new(false);
static VOLUME: AtomicU32 = AtomicU32::new(VOL_START);
/// 設定を「する」に変えた直後に立てる。読み込み済みの番組表と表を、SDに書き直す。
static RESAVE: AtomicBool = AtomicBool::new(false);

fn home_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
}

fn sd_cache_dir() -> std::path::PathBuf {
    home_dir().join(".local/share/kyoteimania")
}

fn settings_path() -> std::path::PathBuf {
    home_dir().join(".config/kyoteimania/settings.json")
}

fn load_settings() {
    if let Ok(b) = std::fs::read(settings_path()) {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b) {
            CACHE_SD.store(v.get("cache_sd").and_then(|x| x.as_bool()).unwrap_or(false), Ordering::SeqCst);
            WIFI_RESET.store(v.get("wifi_reset").and_then(|x| x.as_bool()).unwrap_or(false), Ordering::SeqCst);
            MUTED.store(v.get("muted").and_then(|x| x.as_bool()).unwrap_or(false), Ordering::SeqCst);
            let vol = v.get("volume").and_then(|x| x.as_u64()).map(|x| x as u32).unwrap_or(VOL_START);
            VOLUME.store(if (vol as usize) < VOLUMES.len() { vol } else { VOL_START }, Ordering::SeqCst);
            let s = v.get("sleep_secs").and_then(|x| x.as_u64()).map(|x| x as u32).unwrap_or(30);
            SLEEP_SECS.store(if SLEEP_CHOICES.contains(&s) { s } else { 30 }, Ordering::SeqCst);
        }
    }
    if !CACHE_SD.load(Ordering::SeqCst) {
        // 残さない設定のとき、以前の版が SD に置いた番組表と表は消す(期別成績は残す)
        let _ = std::fs::remove_dir_all(sd_cache_dir().join("prog"));
        let _ = std::fs::remove_dir_all(sd_cache_dir().join("table"));
    }
}

/// 設定を書くのは、設定の画面、消音、音量で変えたときだけ。
fn save_settings() {
    let p = settings_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, serde_json::json!({ "cache_sd": CACHE_SD.load(Ordering::SeqCst), "wifi_reset": WIFI_RESET.load(Ordering::SeqCst), "sleep_secs": SLEEP_SECS.load(Ordering::SeqCst), "muted": MUTED.load(Ordering::SeqCst), "volume": VOLUME.load(Ordering::SeqCst) }).to_string());
}

/// 番組表と、選手と場の表の置き場所。設定に従う。
fn cache_dir() -> std::path::PathBuf {
    if CACHE_SD.load(Ordering::SeqCst) {
        sd_cache_dir()
    } else {
        std::path::PathBuf::from(SHM_DIR).join("kyoteimania")
    }
}

/// 期別成績の置き場所。設定にかかわらず SD に置く(期ごとに 1 回だけ書く)。
fn fan_cache_dir() -> std::path::PathBuf {
    sd_cache_dir()
}

/// 番組表の LZH を、取得したまま(圧縮したまま)置く。開ける範囲(1 週間前から明日まで)より前の日のファイルは消す。
fn prog_cache_path(ymd: &str) -> std::path::PathBuf {
    cache_dir().join("prog").join(format!("b{}.lzh", &ymd[2..]))
}

fn read_prog_cache(ymd: &str) -> Option<Vec<u8>> {
    std::fs::read(prog_cache_path(ymd)).ok()
}

fn write_prog_cache(ymd: &str, bytes: &[u8], keep_from: &str) {
    let p = prog_cache_path(ymd);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
        prune_dated(d, 'b', ".lzh", keep_from);
    }
    let _ = std::fs::write(p, bytes);
}

/// 結果(K)の LZH。終わった日(今日より前)の分は変わらないので、取得したまま置く。開ける範囲より前の日のファイルは消す。
fn results_cache_path(ymd: &str) -> std::path::PathBuf {
    cache_dir().join("results").join(format!("k{}.lzh", &ymd[2..]))
}

fn read_results_cache(ymd: &str) -> Option<Vec<u8>> {
    std::fs::read(results_cache_path(ymd)).ok()
}

fn write_results_cache(ymd: &str, bytes: &[u8], keep_from: &str) {
    let p = results_cache_path(ymd);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
        prune_dated(d, 'k', ".lzh", keep_from);
    }
    let _ = std::fs::write(p, bytes);
}

/// dir の中の「<頭文字>YYMMDD<後ろ>」のファイルのうち、日が keep_from より前のものを消す。
fn prune_dated(dir: &std::path::Path, head: char, tail: &str, keep_from: &str) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let day = name.strip_prefix(head).and_then(|x| x.strip_suffix(tail)).filter(|x| x.len() == 6).map(|x| format!("20{x}"));
            if day.map(|dd| dd.as_str() < keep_from).unwrap_or(false) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// 過去の日の予想に使う、その日付までの表(日付つき)。出来上がったあとは変わらないので、取得したまま置く。
fn dated_table_path(asof: &str) -> std::path::PathBuf {
    Tables::dir().join(format!("d{}.json.gz", &asof[2..]))
}

fn write_dated_table(asof: &str, bytes: &[u8], keep_from: &str) {
    let p = dated_table_path(asof);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
        prune_dated(d, 'd', ".json.gz", keep_from);
    }
    let _ = std::fs::write(p, bytes);
}

/// 期別成績。SD のキャッシュ(期ごとに 1 回書く)を使い、なければダウンロードして残す。
fn load_fan(name: &str) -> Result<HashMap<u32, Racer>, String> {
    let dir = fan_cache_dir();
    let path = dir.join(format!("{name}.lzh"));
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            let b = data::fetch(&data::fan_url(name))?;
            data::unlzh(&b)?; // 残す前に確認する
            let _ = std::fs::create_dir_all(&dir);
            // 古い期を消す。有効な期のファイルだけ残す
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if e.path().extension().map(|x| x == "lzh").unwrap_or(false) {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
            let _ = std::fs::write(&path, &b);
            b
        }
    };
    Ok(data::parse_fan(&data::unlzh(&bytes)?))
}

fn build_day(ymd: &str, prog_lzh: &[u8], fan: &HashMap<u32, Racer>, table: Option<&data::Table>, pr: &Params, perms: &[[usize; 3]]) -> Result<Day, String> {
    let text = data::sjis(&data::unlzh(prog_lzh)?);
    let races = data::parse_program(&text);
    let items = races
        .into_iter()
        .map(|mut race| {
            for b in race.boats.iter_mut().flatten() {
                if let Some(q) = fan.get(&b.toban) {
                    b.full = q.name.clone();
                    b.female = q.sex.map(|v| v == 2.0);
                }
            }
            let fixed = pr.rclass_fixed();
            let xf = model::features(&race, fan, ymd, table, fixed);
            let mut pred = xf.as_ref().map(|x| model::predict(pr, perms, x));
            if let Some(p) = pred.as_mut() {
                pr.restar(p, &race.name, race.venue, race.rno, None);
            }
            let grade = table.map(|t| t.grade(ymd, race.venue).to_string()).unwrap_or_else(|| "Ippan".into());
            let avg_st = std::array::from_fn(|j| race.boats.get(j).and_then(|b| b.as_ref()).and_then(|b| fan.get(&b.toban)).and_then(|q| q.avg_st).unwrap_or(0.165));
            Item { race, pred, grade, avg_st, x: xf, late: None, yellow_off: 0 }
        })
        .collect();
    let table_asof = table.map(|t| t.asof.clone()).unwrap_or_default();
    Ok(Day { ymd: ymd.to_string(), prog: prog_lzh.to_vec(), table_asof, items, results: None })
}

/// 級別と選手 x 会場の回数。新しい 2 つの表を SD カードに残す(書き込みは 1 日 1 回)。
struct Tables {
    list: Vec<data::Table>, // 新しい順
    raw: Vec<Vec<u8>>,      // 取得したままの gz(list と同じ並び)
}

impl Tables {
    fn dir() -> std::path::PathBuf {
        cache_dir().join("table")
    }
    fn load() -> Tables {
        let mut both: Vec<(data::Table, Vec<u8>)> = ["new.json.gz", "old.json.gz"]
            .iter()
            .filter_map(|f| std::fs::read(Self::dir().join(f)).ok())
            .filter_map(|b| data::parse_table(&b).ok().map(|t| (t, b)))
            .collect();
        both.sort_by(|a, b| b.0.asof.cmp(&a.0.asof));
        let (list, raw) = both.into_iter().unzip();
        Tables { list, raw }
    }
    fn newest(&self) -> &str {
        self.list.first().map(|t| t.asof.as_str()).unwrap_or("")
    }
    /// `ymd` より前の結果だけを数えた、最も新しい表。
    fn pick(&self, ymd: &str) -> Option<&data::Table> {
        self.list.iter().find(|t| t.asof.as_str() < ymd)
    }
    fn add(&mut self, gz: &[u8]) -> Result<bool, String> {
        let t = data::parse_table(gz)?;
        if t.asof.as_str() <= self.newest() {
            return Ok(false);
        }
        let dir = Self::dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::rename(dir.join("new.json.gz"), dir.join("old.json.gz"));
        let _ = std::fs::write(dir.join("new.json.gz"), gz);
        self.list.insert(0, t);
        self.list.truncate(2);
        self.raw.insert(0, gz.to_vec());
        self.raw.truncate(2);
        Ok(true)
    }
    /// 置き場所が変わったとき(設定を「する」にしたとき)に、いまの表を書き直す。
    fn resave(&self) {
        let dir = Self::dir();
        let _ = std::fs::create_dir_all(&dir);
        for (i, name) in ["new.json.gz", "old.json.gz"].iter().enumerate() {
            if let Some(b) = self.raw.get(i) {
                let _ = std::fs::write(dir.join(name), b);
            }
        }
    }
}

/// 表にある終わったレースの直前情報を、店に入れる(新しい表を優先)。入れたら、終わったレースの直前の予想を作り直す。
fn set_pv(store: &Arc<Mutex<Store>>, tables: &Tables) {
    let mut pv: HashMap<String, data::PreView> = HashMap::new();
    for t in tables.list.iter().rev() {
        pv.extend(t.pv.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let mut st = store.lock().unwrap();
    if st.pv != pv {
        st.pv = pv;
        apply_before_info(&mut st);
    }
}

/// 日付つきの表で、配布の側になかったもの(この起動の間だけ覚える)。
static TABLES_MISSING: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn table_missing(asof: &str) -> bool {
    TABLES_MISSING.lock().map(|v| v.iter().any(|x| x == asof)).unwrap_or(false)
}

fn table_missed(asof: &str) {
    if let Ok(mut v) = TABLES_MISSING.lock() {
        if !v.iter().any(|x| x == asof) {
            v.push(asof.to_string());
        }
    }
}

/// `ymd` を予想するための表。結果がその前日までのものを使う。残してある 2 つの表のうち
/// それに当たるものがあればそれを使い、なければ該当の日付のものを `past` にダウンロードする(メモリのみ、1 つずつ)。
/// 取得できないときは、これまでどおり、その日より古い残してある表のうち最新のもの(なければ表なし)を使う。
fn table_for<'a>(ymd: &str, tables: &'a Tables, past: &'a mut Option<data::Table>) -> Option<&'a data::Table> {
    let want = add_days(ymd, -1);
    if let Some(t) = tables.pick(ymd).filter(|t| t.asof == want) {
        return Some(t);
    }
    if past.as_ref().map(|t| t.asof != want).unwrap_or(true) {
        // 置いてあれば、それを使う。なければ取得して置く(開ける範囲より前の日のものは消す)
        let kept = std::fs::read(dated_table_path(&want)).ok().and_then(|b| data::parse_table(&b).ok()).filter(|t| t.asof == want);
        if let Some(t) = kept {
            *past = Some(t);
        } else if !table_missing(&want) {
            match data::fetch(&data::table_url_for(&want)) {
                // 配布の側にその日の表がないと分かったら、この起動の間は、同じ日を開くたびに取りに行かない
                Err(e) if e == data::NOT_PUBLISHED => table_missed(&want),
                Err(_) => {}
                Ok(b) => {
                    if let Some(t) = data::parse_table(&b).ok().filter(|t| t.asof == want) {
                        write_dated_table(&want, &b, &add_days(&jst_now().0, -PAST_DAYS - 1));
                        *past = Some(t);
                    }
                }
            }
        }
    }
    match past.as_ref().filter(|t| t.asof == want) {
        Some(t) => Some(t),
        None => tables.pick(ymd),
    }
}

/// 画面に出す月日(YYYYMMDD → 「1/2」)。どの画面でも 0 は付けない。
fn month_day(ymd: &str) -> String {
    format!("{}/{}", ymd[4..6].trim_start_matches('0'), ymd[6..8].trim_start_matches('0'))
}

/// Day of the week of YYYYMMDD in Japanese (日 to 土), by Sakamoto's method.
fn weekday(ymd: &str) -> &'static str {
    const T: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let (Ok(y), Ok(m), Ok(d)) = (ymd[..4].parse::<i64>(), ymd[4..6].parse::<usize>(), ymd[6..8].parse::<i64>()) else {
        return "";
    };
    if !(1..=12).contains(&m) {
        return "";
    }
    let y = if m < 3 { y - 1 } else { y };
    ["日", "月", "火", "水", "木", "金", "土"][((y + y / 4 - y / 100 + y / 400 + T[m - 1] + d) % 7) as usize]
}

/// 画面を今日から `ofs` 日目の日に移す。レース一覧では、新しい日にその会場が開催されていれば
/// 同じ会場にとどまる。
fn switch_day(app: &mut App, st: &Store, today: &str, ofs: i64) {
    let ofs = ofs.clamp(-PAST_DAYS, 1);
    if ofs == app.day_ofs {
        return;
    }
    let cur_ymd = add_days(today, app.day_ofs);
    let cur_v = st.days.get(&cur_ymd).and_then(|d| venues_of(d).get(app.venue_sel).copied());
    app.day_ofs = ofs;
    app.scroll = 0;
    app.race_sel = 0;
    match app.screen {
        Screen::Races if !app.by_time => {
            let nymd = add_days(today, ofs);
            match st.days.get(&nymd).and_then(|d| venues_of(d).iter().position(|v| Some(*v) == cur_v)) {
                Some(i) => app.venue_sel = i,
                None => {
                    app.screen = Screen::Venues;
                    app.venue_sel = 0;
                }
            }
        }
        Screen::Races => {}
        _ => app.venue_sel = 0,
    }
}

fn add_days(ymd: &str, n: i64) -> String {
    // JST のエポック秒の計算で求める
    let y: i64 = ymd[..4].parse().unwrap();
    let m: i64 = ymd[4..6].parse().unwrap();
    let d: i64 = ymd[6..8].parse().unwrap();
    let (yy, mm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468 + n;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dd = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = yoe + era * 400 + if mo <= 2 { 1 } else { 0 };
    format!("{:04}{:02}{:02}", yr, mo, dd)
}

/// 公式の最新の締切予定時刻を、その日のレースに当てる(番組表の時刻は前日の予定)。
fn apply_deadlines(day: &mut Day, ymd: &str, all: &HashMap<(String, u32), Vec<String>>) {
    for it in day.items.iter_mut() {
        if let Some(t) = all.get(&(ymd.to_string(), it.race.venue)).and_then(|v| v.get(it.race.rno as usize - 1)) {
            it.race.deadline = t.clone();
        }
    }
}

/// 公式のレース一覧から、最新の締切予定時刻を取る係。今日のレースがまだ残っている場にだけ、1 場 1 ページ。
/// 取る間隔は 6 秒以上、同じ場は 20 分に 1 回(次のレースが 10 分以内なら 5 分に 1 回)。取れなかったら、5 分後にもう一度。
fn deadline_worker(store: Arc<Mutex<Store>>) {
    let mut last: HashMap<(String, u32), Instant> = HashMap::new();
    loop {
        for _ in 0..30 {
            if STOP.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let (today, sod) = jst_now();
        // 取る場: その日に終わっていないレースがあり、前に取ってから間があいたもの。次のレースが近い場から
        let pick = {
            let st = store.lock().unwrap();
            let Some(day) = st.days.get(&today) else { continue };
            let mut next: HashMap<u32, i64> = HashMap::new();
            for it in &day.items {
                if let Some(d) = deadline_sec(&it.race) {
                    if d >= sod - 600 {
                        let e = next.entry(it.race.venue).or_insert(i64::MAX);
                        *e = (*e).min(d);
                    }
                }
            }
            let mut due: Vec<(i64, u32)> = next
                .into_iter()
                .filter(|(v, d)| {
                    let gap = if *d - sod <= 600 { Duration::from_secs(300) } else { Duration::from_secs(1200) };
                    last.get(&(today.clone(), *v)).map(|t| t.elapsed() >= gap).unwrap_or(true)
                })
                .map(|(v, d)| (d, v))
                .collect();
            due.sort();
            due.first().map(|x| x.1)
        };
        let Some(venue) = pick else { continue };
        let now = Instant::now();
        match deadline::fetch(&today, venue) {
            Ok(times) => {
                last.insert((today.clone(), venue), now);
                let mut st = store.lock().unwrap();
                // その場のレースの数と合うときだけ使う(読み違いを避ける)
                let n = st.days.get(&today).map(|d| d.items.iter().filter(|it| it.race.venue == venue).count()).unwrap_or(0);
                if n > 0 && times.len() == n {
                    st.deadlines.insert((today.clone(), venue), times);
                    let all = st.deadlines.clone();
                    if let Some(day) = st.days.get_mut(&today) {
                        apply_deadlines(day, &today, &all);
                    }
                }
            }
            Err(_) => {
                last.insert((today.clone(), venue), now.checked_sub(Duration::from_secs(900)).unwrap_or(now));
            }
        }
    }
}

/// 前に Wi-Fi をつなぎ直した時刻(終わった時刻)と、つながったか。つなぎ直しは 1 つずつ行い、取得の係の全部で共有する。
static LAST_WIFI_RESET: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// 今つなぎ直してよいか。つながっているのに通信できないときは、ほかの通信を切ることになるので 10 分に 1 回まで。
/// 切れているときは、切るものがないので 30 秒あければよい。
fn may_reset_wifi(since_last: Option<Duration>, connected: bool) -> bool {
    let gap = Duration::from_secs(if connected { 600 } else { 30 });
    since_last.map(|d| d >= gap).unwrap_or(true)
}

/// 通信に失敗したあと(`failed_at` は取りに行った時刻)、設定が「する」なら Wi-Fi をつなぎ直す。
/// Some(つながったか)。つなぎ直さなかったときは None。ほかの係がその間につなぎ直していれば、それを使う。
fn recover_wifi(failed_at: Instant, on_start: impl FnOnce()) -> Option<bool> {
    if !WIFI_RESET.load(Ordering::SeqCst) {
        return None;
    }
    let mut last = LAST_WIFI_RESET.lock().ok()?;
    if last.is_some_and(|(t, ok)| ok && t >= failed_at) {
        return Some(true);
    }
    let connected = wifi_device(&nmcli(&["-t", "-f", "DEVICE,TYPE,STATE", "device"])?).is_some_and(|(_, st)| wifi_connected(&st));
    if !may_reset_wifi(last.map(|(t, _)| t.elapsed()), connected) {
        return None;
    }
    on_start();
    let ok = reset_wifi(&nmcli, &std::thread::sleep);
    data::NET_FAILS.store(0, Ordering::SeqCst);
    *last = Some((Instant::now(), ok));
    Some(ok)
}

/// 3 連単オッズを 1 ページ読む(依頼があったときだけ)。読んだオッズは Store に置くだけで、ファイルには残さない。
/// 通信そのものの失敗で、設定が「する」なら、Wi-Fi をつなぎ直して、もう 1 回だけ取る。
fn odds_worker(store: Arc<Mutex<Store>>) {
    let perms = model::perms();
    loop {
        if STOP.load(Ordering::SeqCst) {
            return;
        }
        let Some((ymd, venue, rno)) = ODDS_REQ.lock().ok().and_then(|mut g| g.take()) else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let key = format!("{ymd}-{venue}-{rno}");
        store.lock().unwrap().odds.entry(key.clone()).or_default().pending = true;
        let started = Instant::now();
        let mut page = data::fetch(&odds::url(&ymd, venue, rno));
        if page.is_err() && data::take_net_fail() && recover_wifi(started, || {}) == Some(true) {
            page = data::fetch(&odds::url(&ymd, venue, rno));
        }
        let res = page.and_then(|b| {
            let html = String::from_utf8_lossy(&b);
            odds::parse(&html, &perms).ok_or_else(|| if data::is_race_page(&html, &ymd, venue, rno) { "オッズを読めませんでした" } else { data::MAINTENANCE }.to_string())
        });
        let (_, sod) = jst_now();
        let mut st = store.lock().unwrap();
        let e = st.odds.entry(key).or_default();
        e.pending = false;
        match res {
            Ok(o) => {
                e.odds = Some(o);
                e.at = format!("{:02}:{:02}", sod / 3600, sod % 3600 / 60);
                e.err = None;
            }
            Err(m) => e.err = Some(m),
        }
        apply_before_info(&mut st);
    }
}

/// 直前情報の取得の係。番組表などの取得(loader)が通信の失敗で長く待たされていても、押した分をすぐ取りに行く。
/// 通信そのものの失敗で、設定が「する」なら、Wi-Fi をつなぎ直して、もう 1 回だけ取る。
fn before_worker(store: Arc<Mutex<Store>>) {
    loop {
        if STOP.load(Ordering::SeqCst) {
            return;
        }
        let Some((ymd, venue, rno)) = BEFORE_REQ.lock().ok().and_then(|mut g| g.take()) else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let key = format!("{ymd}-{venue}-{rno}");
        {
            let mut st = store.lock().unwrap();
            let e = st.before.entry(key.clone()).or_default();
            e.pending = true;
            e.note = None;
        }
        let started = Instant::now();
        let mut res = before::fetch(&ymd, venue, rno);
        if res.is_err() && before::take_net_fail() {
            let note = || {
                if let Ok(mut st) = store.lock() {
                    st.before.entry(key.clone()).or_default().note = Some("Wi-Fiをつなぎ直しています".into());
                }
            };
            match recover_wifi(started, note) {
                Some(true) => {
                    // 早くつながったときも、続けて取るときの間隔をあける
                    std::thread::sleep((before::MIN_GAP + Duration::from_millis(200)).saturating_sub(started.elapsed()));
                    res = before::fetch(&ymd, venue, rno);
                    before::take_net_fail();
                }
                Some(false) => res = Err("Wi-Fiをつなぎ直せませんでした".into()),
                None => {}
            }
        }
        if before::take_unreached() && res.is_err() {
            if let Ok(mut g) = UNREACHED.lock() {
                g.push(key.clone());
            }
        }
        let mut st = store.lock().unwrap();
        let e_key = key.clone();
        let e = st.before.entry(key).or_default();
        e.pending = false;
        e.seq += 1;
        if let Some(w) = before::take_wait() {
            e.wait_until = Some(Instant::now() + w);
        }
        match res {
            Ok(b) => {
                // 展示の前に取ると、展示タイムが空。あとで再取得できるように、理由を残す
                e.note = if b.complete() { None } else { Some("展示タイムがまだです。展示のあとに I で再取得できます".into()) };
                // 保存するのは今日と昨日の分だけ(過去の日を手で開いて取った分は、メモリだけに置く)
                if ymd.as_str() >= add_days(&jst_now().0, -1).as_str() {
                    save_before(&ymd, &b, &e_key);
                }
                e.info = Some(b);
                e.at = Some(Instant::now());
            }
            Err(m) => e.note = Some(m),
        }
        apply_before_info(&mut st);
    }
}

/// 取れた直前情報を置く(アプリを入れ直したり、再起動したりしても、締切後のレースがマクロの一覧から消えないように)。
/// 置くのは今日と昨日の分だけ(古い日のファイルは、書くときに消す)。
fn before_dir() -> std::path::PathBuf {
    cache_dir().join("before")
}

fn save_before(ymd: &str, info: &before::BeforeInfo, key: &str) {
    let d = before_dir();
    let _ = std::fs::create_dir_all(&d);
    let keep_from = add_days(ymd, -1);
    if let Ok(rd) = std::fs::read_dir(&d) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.len() >= 8 && n[..8].chars().all(|c| c.is_ascii_digit()) && n[..8] < *keep_from {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    if let Ok(j) = serde_json::to_vec(info) {
        let _ = std::fs::write(d.join(format!("{key}.json")), j);
    }
}

/// 置いてある直前情報を読む(レースのキー → 直前情報)。置き場所には前の日と今日の分が残る(save_before)ので、両方を読む。
/// 今日の分だけを読んでいたときは、起動し直すと前の日に取った直前情報が消え、前の日のマクロの一覧から外れていた。
fn load_before(today: &str) -> HashMap<String, BeforeState> {
    load_before_from(&before_dir(), &[add_days(today, -1), today.to_string()])
}

fn load_before_from(dir: &std::path::Path, days: &[String]) -> HashMap<String, BeforeState> {
    let mut out = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let Some(key) = n.strip_suffix(".json") else { continue };
            if !days.iter().any(|d| key.starts_with(&format!("{d}-"))) {
                continue;
            }
            if let Some(info) = std::fs::read(e.path()).ok().and_then(|b| serde_json::from_slice::<before::BeforeInfo>(&b).ok()) {
                out.insert(key.to_string(), BeforeState { info: Some(info), ..Default::default() });
            }
        }
    }
    out
}

/// 安定板を使うレース(直前情報にある)では、黄色の★をはずして、灰色の★(★の得点の 5 区分)にする。使わないと分かったら戻す。
/// 日を作り直したときも、これで直前情報から付け直す。
fn apply_before_info(st: &mut Store) {
    let stab: std::collections::HashSet<String> = st.before.iter().filter(|(_, b)| b.info.as_ref().is_some_and(|i| i.weather.stabilizer)).map(|(k, _)| k.clone()).collect();
    let perms = sim::perms();
    let Store { days, before, pv, odds: odds_read, .. } = st;
    for (ymd, day) in days.iter_mut() {
        let (results, items) = (&day.results, &mut day.items);
        for it in items.iter_mut() {
            // 直前情報の値(マクロ用)。取り直したとき(取得回数が変わったとき)だけ作り直す
            let key = format!("{ymd}-{}-{}", it.race.venue, it.race.rno);
            match before.get(&key).and_then(|b| b.info.as_ref().map(|i| (i, b.seq))) {
                Some((info, seq)) if it.late.as_ref().map(|l| l.seq) != Some(seq) => it.late = Some(make_late(it, info, seq, perms)),
                Some(_) => {}
                // ページを取っていなくても、終わったレースは、配信の表の直前情報(締切前に公表された進入・風・波)と、
                // 結果のファイルの展示タイムから作る。直前情報が表にないレースは、作らない(結果の進入・風・波は使わない)
                None => match results.as_ref().and_then(|m| m.get(&(it.race.venue, it.race.rno))).and_then(|r| direct_from_result(r, pv.get(&key))) {
                    Some(d) if it.late.as_ref().map(|l| l.seq) != Some(RESULT_SEQ) => it.late = Some(late_from(it, d, false, RESULT_SEQ, perms)),
                    Some(_) => {}
                    None => it.late = None,
                },
            }
            // 読んだオッズがあれば、直前の予想の厳選の EV(マクロの条件用)
            if let Some(l) = it.late.as_mut() {
                l.ev = match (&l.pred, odds_read.get(&key).and_then(|o| o.odds.as_ref())) {
                    (Some(p), Some(o)) => odds::pick_ev(p, o),
                    _ => None,
                };
            }
            let on = stab.contains(&key);
            if let Some(p) = it.pred.as_mut() {
                if on && p.yellow > 0 {
                    it.yellow_off = p.yellow;
                    p.yellow = 0;
                } else if !on && it.yellow_off > 0 {
                    p.yellow = it.yellow_off;
                    it.yellow_off = 0;
                }
            }
        }
    }
}

/// nmcli を実行し、成功したら出力を返す(状態の名前は英語で読む)。
fn nmcli(args: &[&str]) -> Option<String> {
    let o = std::process::Command::new("nmcli").env("LC_ALL", "C").args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// `nmcli -t -f DEVICE,TYPE,STATE device` の出力から、Wi-Fi の機器の名前と状態。
fn wifi_device(out: &str) -> Option<(String, String)> {
    out.lines().find_map(|l| {
        let (dev, st) = l.split_once(":wifi:")?;
        Some((dev.to_string(), st.to_string()))
    })
}

fn wifi_connected(state: &str) -> bool {
    state == "connected" || state.starts_with("connected ")
}

/// Wi-Fi をつなぎ直し、つながったかを返す。つながっていれば切ってから、切れていればそのまま接続を頼む。
/// 電波が切ってあれば入れる。接続できなければ、電波を入れ直してもう一度頼む(電波を入れ直すだけでは、つながらないことがある)。
fn reset_wifi(run: &dyn Fn(&[&str]) -> Option<String>, sleep: &dyn Fn(Duration)) -> bool {
    let device = || run(&["-t", "-f", "DEVICE,TYPE,STATE", "device"]).and_then(|o| wifi_device(&o));
    let Some((dev, state)) = device() else { return false };
    // 電波を入れた直後は、機器が使えるようになるまで接続を頼めない
    let radio_on = || {
        run(&["radio", "wifi", "on"]);
        for _ in 0..10 {
            sleep(Duration::from_secs(1));
            if device().is_some_and(|(_, st)| st != "unavailable") {
                break;
            }
        }
    };
    let connect = || {
        for i in 0..3 {
            if i > 0 {
                sleep(Duration::from_secs(4)); // 近くの電波を探し終わるのを待つ
            }
            if run(&["-w", "20", "device", "connect", &dev]).is_some() {
                return true;
            }
        }
        false
    };
    if wifi_connected(&state) {
        run(&["device", "disconnect", &dev]);
        sleep(Duration::from_secs(3));
    } else if state == "unavailable" {
        radio_on();
    }
    let ok = connect() || {
        run(&["radio", "wifi", "off"]);
        sleep(Duration::from_secs(3));
        radio_on();
        connect()
    };
    if ok {
        sleep(Duration::from_secs(2)); // 名前を引けるようになるまで
    }
    ok
}

/// 取得に失敗してから、次に試すまでの間。失敗が続くほど長くし、30 分を上限にする。
fn retry_wait(failures: u32) -> Duration {
    const STEPS: [u64; 5] = [30, 60, 180, 600, 1800];
    Duration::from_secs(STEPS[(failures.saturating_sub(1) as usize).min(STEPS.len() - 1)])
}

/// バックグラウンドの読み込み。開始時と日付が変わったあとは今日の番組表、17:00 以降は明日の番組表を取る。
/// ダウンロードに失敗したら、30 秒後、1 分後、3 分後、10 分後、以降は 30 分おきにやり直す。`refresh` はすぐやり直す。
fn loader(store: Arc<Mutex<Store>>, refresh: Arc<AtomicBool>) {
    let pr = model::params();
    let perms = model::perms();
    let mut fans: HashMap<String, HashMap<u32, Racer>> = HashMap::new();
    let mut tables = Tables::load();
    set_pv(&store, &tables);
    // 過去 1 日分の表。メモリのみで書き込まない。その前日が結果の最終日になる。
    let mut past: Option<data::Table> = None;
    let mut table_try: (String, u32, Option<Instant>) = (String::new(), 0, None); // 日, 試行回数, 最後の試行
    // 今日の番組表を最後に確かめた時間帯(日, 3 時間ごとの枠)と、取れなかった時刻
    let mut prog_slot: (String, i64) = (String::new(), -1);
    let mut prog_fail: Option<Instant> = None;
    loop {
        if STOP.load(Ordering::SeqCst) {
            return;
        }
        let manual = refresh.swap(false, Ordering::SeqCst);
        // 通信の失敗が 3 回続いたら(設定が「する」のときだけ)Wi-Fi をつなぎ直す
        if data::NET_FAILS.load(Ordering::SeqCst) >= 3 {
            let done = recover_wifi(Instant::now(), || store.lock().unwrap().message = "Wi-Fiをつなぎ直しています".into());
            if let Some(ok) = done {
                store.lock().unwrap().message = if ok { "Wi-Fiをつなぎ直しました".into() } else { "Wi-Fiをつなぎ直せませんでした".into() };
                if ok {
                    refresh.store(true, Ordering::SeqCst);
                }
            }
        }
        let (today, sod) = jst_now();
        let yesterday = add_days(&today, -1);
        if RESAVE.swap(false, Ordering::SeqCst) {
            tables.resave();
            let st = store.lock().unwrap();
            let window = add_days(&today, -PAST_DAYS);
            for (ymd, day) in st.days.iter() {
                if *ymd >= window {
                    write_prog_cache(ymd, &day.prog, &window);
                }
            }
        }
        // 表。昨日を数えていないときに取る。30 分あけて、1 日 6 回まで
        if table_try.0 != today {
            table_try = (today.clone(), 0, None);
        }
        if tables.newest() < yesterday.as_str()
            && (manual || table_try.2.map(|t| t.elapsed() >= retry_wait(table_try.1)).unwrap_or(true))
        {
            let got = data::fetch(data::TABLE_URL).and_then(|b| tables.add(&b));
            if matches!(got, Ok(true)) {
                set_pv(&store, &tables);
            }
            if !matches!(got, Ok(true)) {
                table_try.1 += 1;
                table_try.2 = Some(Instant::now());
            }
            // 予想に使った表が現在有効な表より古い日を作り直す
            let stale: Vec<(String, Vec<u8>)> = {
                let st = store.lock().unwrap();
                st.days
                    .values()
                    .filter(|d| d.table_asof != add_days(&d.ymd, -1) && tables.pick(&d.ymd).map(|t| t.asof.as_str()).unwrap_or("") != d.table_asof)
                    .map(|d| (d.ymd.clone(), d.prog.clone()))
                    .collect()
            };
            for (ymd, prog) in stale {
                let fname = data::fan_for(&ymd);
                if let Some(fan) = fans.get(&fname) {
                    let table = table_for(&ymd, &tables, &mut past);
                    if let Ok(mut day) = build_day(&ymd, &prog, fan, table, &pr, &perms) {
                        let mut st = store.lock().unwrap();
                        if let Some(old) = st.days.get_mut(&ymd) {
                            day.results = old.results.take();
                            *old = day;
                        }
                        apply_before_info(&mut st);
                    }
                }
            }
        }
        let view = store.lock().unwrap().view.clone();
        let oldest = add_days(&today, -PAST_DAYS);
        let past_view = (view.as_str() < yesterday.as_str() && view >= oldest).then(|| view.clone());
        // 今日の番組表は、前日に取った分にナイターなどの場が載っていないことがある。起動時と 3 時間ごとに取り直し、違っていたら作り直す
        let slot = (today.clone(), sod / 10800);
        if prog_slot != slot && prog_fail.map(|t| t.elapsed() >= Duration::from_secs(600)).unwrap_or(true) {
            match data::fetch(&data::program_url(&today)).and_then(|b| data::unlzh(&b).map(|_| b)) {
                Ok(b) => {
                    prog_slot = slot;
                    prog_fail = None;
                    if read_prog_cache(&today).as_deref() != Some(b.as_slice()) {
                        write_prog_cache(&today, &b, &add_days(&today, -PAST_DAYS));
                        store.lock().unwrap().days.remove(&today);
                    }
                }
                Err(_) => prog_fail = Some(Instant::now()),
            }
        }
        let mut want = vec![today.clone(), yesterday.clone()];
        if sod >= 17 * 3600 {
            want.push(add_days(&today, 1));
        }
        want.extend(past_view.clone());
        for ymd in want {
            let due = {
                let mut st = store.lock().unwrap();
                // 過去の日は画面に出している間だけ残す
                st.days.retain(|k, _| *k >= yesterday || Some(k) == past_view.as_ref());
                if st.days.contains_key(&ymd) {
                    false
                } else {
                    let (n, last) = st.tries.get(&ymd).cloned().unwrap_or((0, None));
                    manual || last.map(|t| t.elapsed() >= retry_wait(n)).unwrap_or(true)
                }
            };
            if !due {
                continue;
            }
            let fname = data::fan_for(&ymd);
            let res = (|| -> Result<Day, String> {
                if !fans.contains_key(&fname) {
                    fans.insert(fname.clone(), load_fan(&fname)?);
                }
                let b = match read_prog_cache(&ymd) {
                    Some(b) => b,
                    None => {
                        // 置いてあるものを読むだけなら通信しないので、取得中と出すのは、取りに行くときだけ
                        if ymd == today || Some(&ymd) == past_view.as_ref() {
                            store.lock().unwrap().message = format!("{} の番組表を取得中", month_day(&ymd));
                        }
                        let b = data::fetch(&data::program_url(&ymd))?;
                        data::unlzh(&b)?; // 保存の前に確かめる
                        write_prog_cache(&ymd, &b, &add_days(&today, -PAST_DAYS)); // 開ける範囲の日は置く(古い日は消す)
                        b
                    }
                };
                let table = table_for(&ymd, &tables, &mut past);
                let built = build_day(&ymd, &b, &fans[&fname], table, &pr, &perms);
                if built.is_err() {
                    let _ = std::fs::remove_file(prog_cache_path(&ymd)); // 壊れた保存は使わない
                }
                built
            })();
            let mut st = store.lock().unwrap();
            match res {
                Ok(day) => {
                    st.message.clear();
                    let mut day = day;
                    apply_deadlines(&mut day, &ymd, &st.deadlines);
                    st.days.insert(ymd.clone(), day);
                    apply_before_info(&mut st);
                }
                Err(e) => {
                    let ent = st.tries.entry(ymd.clone()).or_insert((0, None));
                    ent.0 += 1;
                    ent.1 = Some(Instant::now());
                    st.message = if ymd == today || Some(&ymd) == past_view.as_ref() { if e.is_ascii() { format!("取得できません: {}", e.chars().take(30).collect::<String>()) } else { e.chars().take(30).collect::<String>() } } else { String::new() };
                }
            }
        }
        // 結果(K)。昨日の分と、21:30 以降は今日の分
        let mut rwant = vec![yesterday.clone()];
        if sod >= 21 * 3600 + 1800 {
            rwant.push(today.clone());
        }
        rwant.extend(past_view.clone());
        for ymd in rwant {
            let key = format!("K{ymd}");
            let due = {
                let st = store.lock().unwrap();
                match st.days.get(&ymd) {
                    Some(d) if d.results.is_none() => {
                        let (n, last) = st.tries.get(&key).cloned().unwrap_or((0, None));
                        manual || (n < 3 && last.map(|t| t.elapsed() >= Duration::from_secs(1800)).unwrap_or(true))
                    }
                    _ => false,
                }
            };
            if !due {
                continue;
            }
            // 終わった日(今日より前)の結果は変わらないので、置いてあればそれを使い、なければ取得して置く
            let finished = ymd < today;
            let kept = if finished { read_results_cache(&ymd).and_then(|b| data::unlzh(&b).ok()).map(|raw| data::parse_results(&data::sjis(&raw))).filter(|r| !r.is_empty()) } else { None };
            let res = match kept {
                Some(r) => Ok(r),
                None => data::fetch(&data::results_url(&ymd)).and_then(|b| {
                    let r = data::parse_results(&data::sjis(&data::unlzh(&b)?));
                    if finished && !r.is_empty() {
                        write_results_cache(&ymd, &b, &add_days(&today, -PAST_DAYS));
                    }
                    Ok(r)
                }),
            };
            let mut st = store.lock().unwrap();
            match res {
                Ok(r) if !r.is_empty() => {
                    if let Some(d) = st.days.get_mut(&ymd) {
                        d.results = Some(r);
                    }
                    // 終わったレースの直前情報(マクロ用)を、結果から作る
                    apply_before_info(&mut st);
                }
                _ => {
                    let ent = st.tries.entry(key).or_insert((0, None));
                    ent.0 += 1;
                    ent.1 = Some(Instant::now());
                }
            }
        }
        for _ in 0..50 {
            if refresh.load(Ordering::SeqCst) || RESAVE.load(Ordering::SeqCst) || STOP.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

// ---------- 画面 ----------

#[derive(PartialEq, Clone, Copy, Debug)]
enum Screen {
    Venues,
    Races,
    Detail,
    Before,
    Sim,
    Help,
    Settings,
    About,
    Macro,
    MacroLoad,
    MacroShare,
    Notify,
    /// ゲームを選ぶメニュー
    GameMenu,
    /// ミニゲーム「スタート勝負」
    Game,
    /// 予想ゲーム
    Quiz,
}

/// 文字を打ち込んでいる欄。
#[derive(PartialEq, Clone, Copy)]
enum Input {
    Code,
}

/// 通知の設定の文字の入力(英数字と記号。大文字は Tab、記号は ↑↓ で選んで Space)。
struct TextIn {
    field: usize,
    text: String,
    caps: bool,
    sym: usize,
}

/// 入力の欄に置ける記号(キーボードにない記号)。
const SYMBOLS: [char; 12] = [':', '_', '?', '=', '&', '%', '+', '#', '@', '~', '!', ';'];
/// 通知の設定の 1 項目の長さの上限(LINE のトークンは 170 字ほど)。
const TEXT_IN_MAX: usize = 300;

struct App {
    screen: Screen,
    back: Screen,
    /// 説明(H)と設定(P)を開いた元の画面(Esc で戻る先)。`back`(マクロの画面から一覧へ戻る先など)は、これでは書き換えない。
    overlay_back: Screen,
    day_ofs: i64, // -7(1 週間前)から -1 昨日、0 今日、1 明日
    venue_sel: usize,
    race_sel: usize,
    /// 詳細を開いている間、「これから」の一覧の基準の時刻を固める(締切が過ぎても、見ているレースの並びを変えない)。
    frozen_from: Option<i64>,
    scroll: usize,
    /// 詳細の画面のページ: 0 本線、1 ボックス、2 選手。
    detail_page: usize,
    marks: HashSet<String>,
    alerted: HashSet<(String, u8)>,
    /// 直前情報の自動取得: レースのキー → (取った回数、最後に取りに行った時刻)。
    auto_try: HashMap<String, (u32, Instant)>,
    odds_try: HashMap<String, u32>, // 自動でオッズを読んだ回数(レースのキー → 回数)
    /// 直前情報の通知が出たレース(場、R)。画面を、そのレースの詳細に移す。
    jump_to: Option<(u32, u32)>,
    /// 自動で取りに行った時刻(1 時間に取れる回数の制限を、手で取る分に残すため)。
    auto_hour: std::collections::VecDeque<Instant>,
    banner: Option<(String, Instant)>,
    /// 直前情報の画面に出すレース: (日付、場の番号、レース番号、場の名前)。
    before_race: Option<(String, u32, u32, String)>,
    /// 展開シミュレータの画面の状態。
    sim: Option<SimCtx>,
    /// I で直前情報を取りに行った。受け取れたら、そのまま展開の画面へ進む。
    before_goto_sim: bool,
    /// 展開の画面で、直前情報を再取得している(再取得前の取得回数)。終わったら、結果を知らせる。
    sim_refetch: Option<u32>,
    muted: bool,
    vol: usize,
    status: Status,
    help_page: usize,
    scratched: HashMap<String, Vec<usize>>,
    by_time: bool,  // true: 全場のレースを時間順に並べた一覧
    upcoming: bool, // by_time のとき true: 今の時刻以降のレースだけ
    only_b1: bool,  // by_time のとき true: 黄色の★のレースだけ(全日)
    settings_sel: usize, // 設定の画面で選んでいる項目
    about_page: usize,
    notifier: Option<notify::Notifier>, // 通知を送る係(Telegram・LINE・Webhook)
    ncfg: notify::Config,               // 通知の設定
    notify_sel: usize,                  // 通知の送り先の画面で選んでいる項目
    text_in: Option<TextIn>,            // 通知の設定の文字の入力
    banner_origin: Option<Screen>,      // 下に出している知らせが、キー操作で出た画面(締切の通知など、操作で出たのでない知らせは None)
    /// 画面が暗い間に出た通知。気づくまで(画面が点いてから、次にキーを押すまで)消さない
    banner_hold: bool,
    banner_seen: Option<Instant>,       // 最後に調べた知らせの時刻(新しい知らせかどうかの判断用)
    mac: macros::Macro,      // 画面で組んでいるマクロ
    mac_stem: Option<String>, // SD に保存した・読み込んだときのファイル名
    mac_on: bool,            // マクロを使っている(絞り込み・印・通知・集計が働く)
    mac_sel: usize,          // マクロの画面で選んでいる行
    mac_part: u8,            // 条件の行で変える所: 0 項目、1 比べ方、2 値
    mac_scroll: usize,
    only_mac: bool, // by_time のとき true: マクロに当てはまるレースだけ(全日)
    input: Option<(Input, String)>,
    name_in: Option<name_input::NameInput>, // マクロの名前の入力(日本語も)
    anthy: Option<anthy::AnthyEngine>,      // かな漢字変換(初めて変換するときに作る)
    load_names: Vec<(String, String)>,      // (ファイル名, 表示する名前)
    load_sel: usize,
    game: start_game::Game,
    quiz: quiz::Quiz,
    game_sel: usize, // ゲームのメニューで選んでいる項目
    quiz_drop: bool, // 途中の予想ゲームを最初からにする確認を出している
    del_armed: Option<String>, // 読み込みの一覧で D を 1 度押したマクロ(もう 1 度で消す)
}

const KEY_W: u16 = 17;
/// 展開ボードの、水面の上に描く線と補足の文字。
const LINE: u16 = rgb(120, 165, 195);
const PALE: u16 = rgb(185, 210, 228);
const KEY_I: u16 = 23;
const KEY_D: u16 = 32;
const KEY_G: u16 = 34;
const KEY_K: u16 = 37;
const KEY_L: u16 = 38;
const KEY_N: u16 = 49;
const KEY_E: u16 = 18;
const KEY_O: u16 = 24;
const KEY_9: u16 = 10;
const KEY_0: u16 = 11;
const KEY_SPACE: u16 = 57;

/// 打ち込みの欄で、キーの番号を文字にする(英数字と記号)。
fn key_char(k: u16) -> Option<char> {
    const ROW1: &str = "1234567890-";
    const QW: &str = "qwertyuiop";
    const AS: &str = "asdfghjkl";
    const ZX: &str = "zxcvbnm";
    match k {
        2..=12 => ROW1.chars().nth((k - 2) as usize),
        16..=25 => QW.chars().nth((k - 16) as usize),
        30..=38 => AS.chars().nth((k - 30) as usize),
        44..=50 => ZX.chars().nth((k - 44) as usize),
        51 => Some(','), // かなでは「、」
        52 => Some('.'), // 「。」
        53 => Some('/'), // 「・」
        _ => None,
    }
}

/// 使っているマクロのファイル名を残す場所(起動したときに読み込む)。
fn active_macro_path() -> std::path::PathBuf {
    home_dir().join(".config/kyoteimania/macro.txt")
}

fn save_active_macro(stem: Option<&str>) {
    let p = active_macro_path();
    match stem {
        Some(s) => {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(p, s);
        }
        None => {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// マクロの行の数: 条件の数と、動きの 5 行。
fn macro_rows(app: &App) -> usize {
    app.mac.conds.len() + 5
}

/// 一覧の絞り込みに使うマクロ(マクロの一覧のときだけ)。
fn mac_filter<'a>(app: &'a App, perms: &'a [[usize; 3]]) -> Option<(&'a macros::Macro, &'a [[usize; 3]])> {
    if app.only_mac && app.mac_on { Some((&app.mac, perms)) } else { None }
}

/// その日のマクロの成績(当てはまるレースで、本線とボックスを 100 円ずつ)。
fn macro_day_result(app: &App, day: &Day, perms: &[[usize; 3]]) -> macros::DayResult {
    let its: Vec<&Item> = day.items.iter().filter(|it| mac_match(&app.mac, it, perms)).collect();
    let tl = tally_items(day, perms, &its, app.mac.uses_late());
    macros::DayResult { races: tl.races, line_hits: tl.line_hits, line_ret: tl.line_ret, box_hits: tl.box_hits, box_ret: tl.box_ret, p_sum: tl.p_sum, pick_races: tl.pick_races, pick_hits: tl.pick_hits, pick_tickets: tl.pick_tickets, pick_ret: tl.pick_ret }
}

const VOLUMES: [f32; 3] = [0.3, 0.6, 1.0];
/// 初めて使うときの音量の番号。
const VOL_START: u32 = 1;


fn deadline_sec(r: &Race) -> Option<i64> {
    let (h, m) = r.deadline.split_once(':')?;
    Some(h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60)
}

fn race_key(ymd: &str, r: &Race) -> String {
    format!("{ymd}-{}-{}", r.venue, r.rno)
}

fn stars(n: u8) -> String {
    (0..5).map(|i| if i < n { '★' } else { '☆' }).collect()
}

/// 一覧と詳細の★の表示: 黄色の★があるレースは黄色の★を数だけ(1〜5)、ないレースは今までの★(灰色)。
fn star_cell(p: &Prediction) -> (String, u16) {
    if p.yellow > 0 {
        (stars(p.yellow), HI)
    } else {
        (stars(p.star), STAR)
    }
}

fn combo_text(perms: &[[usize; 3]], i: usize) -> String {
    let c = perms[i];
    format!("{}-{}-{}", c[0] + 1, c[1] + 1, c[2] + 1)
}

fn fmt_left(sec: i64) -> String {
    if sec < 0 {
        "締切".into()
    } else if sec < 3600 {
        format!("{}:{:02}", sec / 60, sec % 60)
    } else {
        format!("{}時間", sec / 3600)
    }
}

/// 一覧に出すレース。by_time のときは、全場のレースを締切の時刻順(同じ時刻は場の番号順)に並べる。
/// b1_only なら、黄色の★(ボックス向きの目安)のレースだけにする。
/// from が Some(今の時刻の秒)なら、締切が 1 分前より後のレースだけにする(今日の「これから」の一覧)。
fn race_list(day: &Day, by_time: bool, from: Option<i64>, b1_only: bool, venue: Option<u32>) -> Vec<&Item> {
    race_list_m(day, by_time, from, b1_only, venue, None)
}

/// race_list に、マクロに当てはまるレースだけに絞る指定を足したもの(mac が Some のとき)。
fn race_list_m<'a>(day: &'a Day, by_time: bool, from: Option<i64>, b1_only: bool, venue: Option<u32>, mac: Option<(&macros::Macro, &[[usize; 3]])>) -> Vec<&'a Item> {
    let mut v: Vec<&Item> = day
        .items
        .iter()
        .filter(|it| by_time || Some(it.race.venue) == venue)
        .filter(|it| !b1_only || it.pred.as_ref().map(|p| p.yellow > 0).unwrap_or(false))
        .filter(|it| mac.map(|(m, perms)| mac_match(m, it, perms)).unwrap_or(true))
        .filter(|it| from.map(|sod| deadline_sec(&it.race).map(|d| d - sod > -60).unwrap_or(true)).unwrap_or(true))
        .collect();
    if by_time {
        v.sort_by_key(|it| (deadline_sec(&it.race).unwrap_or(i64::MAX), it.race.venue, it.race.rno));
    }
    v
}

/// レースがマクロの条件をすべて満たすか。
fn mac_match(m: &macros::Macro, it: &Item, perms: &[[usize; 3]]) -> bool {
    macros::RaceView { race: &it.race, pred: it.pred.as_ref(), grade: &it.grade, perms, late: it.late.as_ref() }.matches(m)
}

/// 時間順の一覧が「これから」だけのとき、今の時刻を返す(今日だけ)。
fn from_now(app: &App, sod: i64) -> Option<i64> {
    if app.by_time && app.upcoming && !app.only_b1 && !app.only_mac && app.day_ofs == 0 {
        Some(app.frozen_from.unwrap_or(sod))
    } else {
        None
    }
}

fn venue_name(v: u32) -> &'static str {
    data::VENUES[(v as usize).saturating_sub(1).min(23)]
}

fn venues_of(day: &Day) -> Vec<u32> {
    let mut v: Vec<u32> = vec![];
    for it in &day.items {
        if !v.contains(&it.race.venue) {
            v.push(it.race.venue);
        }
    }
    v.sort();
    v
}

/// 待っている間の絵を進める秒。
fn spin_secs() -> f32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as f32 / 1000.0
}

/// 夜の水面を背景にする画面か(ゲームは、自分の背景を描く)。
fn is_night(app: &App) -> bool {
    !matches!(app.screen, Screen::GameMenu | Screen::Game | Screen::Quiz)
}

fn header(fb: &mut Fb, t: &Text, app: &App, title: &str) {
    let (_, sod) = jst_now();
    theme::header_board(fb);
    t.draw(fb, 2.0, -1.5, &format!("{:02}:{:02}", sod / 3600, sod / 60 % 60), 13.0, ORANGE);
    t.draw(fb, 42.0, -1.5, title, 13.0, FG);
    let x = draw_status(fb, t, &app.status);
    let snd = if app.muted { "音×".to_string() } else { format!("音{}", app.vol + 1) };
    t.draw_right(fb, x - 6.0, 1.0, &snd, 12.0, DIM);
}

/// 下の行が画面の幅を超えて、横にスクロールしているか(スクロール中は、メインの繰り返しが細かく描き直す)。
static FOOT_SCROLL: AtomicBool = AtomicBool::new(false);

/// ティッカーの、文字の終わりと次の始まりの間の空き(px)。
const TICKER_GAP: f32 = 40.0;

/// 下の行の文字のずれ(px)。止まらずに左へ流し、一周(文字の幅 + 空き)で最初に戻る。
fn ticker_offset(w: f32, elapsed_ms: u128) -> f32 {
    const SPEED: f32 = 45.0; // px/秒
    (elapsed_ms as f32 / 1000.0 * SPEED) % (w + TICKER_GAP)
}

/// 画面下の操作の案内(色の違う文字をつなげたもの)。13 px で描き、幅に収まらないときは縮めず、ティッカーのように流す。
fn footer_runs(fb: &mut Fb, t: &Text, runs: &[(&str, u16)]) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let size = 13.0_f32;
    let avail = fb.w as f32 - 4.0;
    let w: f32 = runs.iter().map(|(s, _)| t.width(s, size)).sum();
    let scroll = w > avail;
    FOOT_SCROLL.store(scroll, Ordering::Relaxed);
    let y = fb.h as f32 - (size + 3.0);
    let x0 = 2.0 - if scroll { ticker_offset(w, START.get_or_init(Instant::now).elapsed().as_millis()) } else { 0.0 };
    // 流すときは、末尾の右に先頭をもう一度つなげて描く(継ぎ目なく一周する)
    for k in 0..if scroll { 2 } else { 1 } {
        let mut x = x0 + k as f32 * (w + TICKER_GAP);
        for (s, c) in runs {
            x = t.draw(fb, x, y, s, size, *c);
        }
    }
}

fn footer(fb: &mut Fb, t: &Text, s: &str) {
    footer_runs(fb, t, &[(s, FOOT)]);
}

fn star_stat(pr: &Params, star: u8) -> Option<&model::StarStat> {
    pr.stars.get("train").and_then(|m| m.get(&star.to_string()))
}

fn draw(fb: &mut Fb, t: &Text, app: &mut App, store: &Store, pr: &Params, perms: &[[usize; 3]]) {
    const DIM: u16 = theme::PALE;
    if is_night(app) {
        theme::night(fb);
    } else {
        fb.clear(BG);
    }
    let (today, sod) = jst_now();
    let ymd = add_days(&today, app.day_ofs);
    let dname = match app.day_ofs {
        -1 => "昨日 ",
        0 => "今日 ",
        1 => "明日 ",
        _ => "",
    };
    let dlabel = format!("{}{}({})", dname, month_day(&ymd), weekday(&ymd));
    if app.screen == Screen::Help {
        draw_help(fb, t, app, pr);
        return;
    }
    if app.screen == Screen::Settings {
        draw_settings(fb, t, app);
        return;
    }
    if app.screen == Screen::Notify {
        draw_notify(fb, t, app);
        return;
    }
    if app.screen == Screen::About {
        draw_about(fb, t, app);
        return;
    }
    if matches!(app.screen, Screen::Macro | Screen::MacroLoad | Screen::MacroShare) {
        draw_macro(fb, t, app, store, perms, &ymd);
        return;
    }
    if app.screen == Screen::Before {
        draw_before(fb, t, app, store);
        return;
    }
    if app.screen == Screen::GameMenu {
        let on_quiz = app.game_sel == 1 && app.quiz.playing();
        let about = if app.quiz_drop { "もう一度 N で消して最初から" } else { quiz::GAMES[app.game_sel].1 };
        quiz::draw_menu(fb, t, app.game_sel, [quiz::Label { text: start_game::best_label(app.game.best).unwrap_or_else(|| "まだ記録なし".into()), ..Default::default() }, app.quiz.menu_label()], about);
        header(fb, t, app, "ゲーム");
        footer(fb, t, if on_quiz { "F↑ X↓ 選ぶ  Enter 続きから  N 最初から  Esc 戻る" } else { "F↑ X↓ 選ぶ  Enter 始める  Esc 戻る" });
        draw_banner(fb, t, app);
        return;
    }
    if app.screen == Screen::Quiz {
        quiz::draw(fb, t, &app.quiz, Instant::now());
        header(fb, t, app, app.quiz.title());
        footer(fb, t, app.quiz.hint());
        draw_banner(fb, t, app);
        return;
    }
    if app.screen == Screen::Game {
        header(fb, t, app, "スタート勝負");
        start_game::draw(fb, t, &app.game, Instant::now());
        footer(fb, t, app.game.hint());
        draw_banner(fb, t, app);
        return;
    }
    if app.screen == Screen::Sim {
        draw_sim(fb, t, app, store);
        // 再取得の待ちのカウントダウン(待っている間は、知らせの代わりにこれを出す)
        let left = app.sim.as_ref().and_then(|cx| wait_left(store.before.get(&cx.key)));
        match left {
            Some(n) => {
                let y = fb.h as i32 - 32;
                fb.rect(0, y, fb.w as i32, 32, HI);
                t.draw(fb, 4.0, y as f32 + 6.0, &format!("再取得まで、あと{n}秒"), 16.0, BG);
            }
            None => draw_banner(fb, t, app),
        }
        return;
    }
    let Some(day) = store.days.get(&ymd) else {
        header(fb, t, app, &format!("KyoteiMania {dlabel}"));
        let msg = if !store.message.is_empty() {
            store.message.clone()
        } else if app.day_ofs == 1 {
            "明日の番組表はまだ出ていません".to_string()
        } else if app.day_ofs < 0 {
            format!("{} の番組表を取得中", month_day(&ymd))
        } else {
            "番組表を待っています".to_string()
        };
        // 失敗の知らせと、まだ出ていない番組表は、待っても変わらないので、文字だけにする
        let busy = if store.message.is_empty() { app.day_ofs != 1 } else { store.message.ends_with("取得中") || store.message.ends_with("つなぎ直しています") };
        if busy {
            theme::waiting(fb, t, &msg, spin_secs());
        } else {
            t.draw(fb, 8.0, 60.0, &msg, 14.0, FG);
        }
        footer(fb, t, "Z←C→ 日付  T 今日  A 明日  R 再取得  Y ゲーム  Q 終了");
        if busy {
            FOOT_SCROLL.store(true, Ordering::Relaxed); // 艇が回る間は、細かく描き直す
        }
        return;
    };
    let vs = venues_of(day);
    if vs.is_empty() {
        app.screen = Screen::Venues;
    }
    app.venue_sel = app.venue_sel.min(vs.len().saturating_sub(1));
    match app.screen {
        Screen::Venues => {
            header(fb, t, app, &format!("KyoteiMania {dlabel}"));
            const ROW: i32 = 17;
            let rows = 8usize;
            if app.venue_sel < app.scroll {
                app.scroll = app.venue_sel;
            }
            if app.venue_sel >= app.scroll + rows {
                app.scroll = app.venue_sel + 1 - rows;
            }
            for (i, v) in vs.iter().enumerate().skip(app.scroll).take(rows) {
                let y = 18 + (i - app.scroll) as i32 * ROW;
                if i == app.venue_sel {
                    theme::selected(fb, y, ROW);
                }
                let its: Vec<&Item> = day.items.iter().filter(|it| it.race.venue == *v).collect();
                let next = its.iter().find(|it| app.day_ofs != 0 || deadline_sec(&it.race).map(|d| d - sod > -60).unwrap_or(false));
                let n5 = its.iter().filter(|it| it.pred.as_ref().map(|p| p.star == 5).unwrap_or(false)).count();
                let yf = y as f32;
                t.draw(fb, theme::LANE + 2.0, yf, data::VENUES[(*v as usize).saturating_sub(1).min(23)], 13.0, FG);
                let vt = day.results.as_ref().map(|_| tally(day, perms, Some(*v)));
                match (vt, next) {
                    (Some(tl), _) if tl.races > 0 => {
                        t.draw(fb, 76.0, yf, &format!("本線 的中 {}/{}", tl.line_hits, tl.races), 13.0, FG);
                    }
                    (_, Some(it)) => {
                        t.draw(fb, 76.0, yf, &format!("次 {}R {}", it.race.rno, it.race.deadline), 13.0, FG);
                        // 締切まで 30 分以内なら、大時計と残りの分
                        let left = deadline_sec(&it.race).unwrap_or(0) - sod;
                        if app.day_ofs == 0 && (0..=1800).contains(&left) {
                            theme::clock(fb, 224, y + 2, left as f32 / 60.0);
                            let c = if left < 180 { RED } else if left < 300 { HI } else { FG };
                            t.draw(fb, 240.0, yf, &format!("{}分", (left + 59) / 60), 13.0, c);
                        }
                    }
                    _ => {
                        t.draw(fb, 76.0, yf, "終了", 13.0, DIM);
                    }
                }
                let s5 = format!("★×{n5}"); // この会場の★5 のレース数
                // 黄色の★のレースが 1 つでもある場は黄色、ほかは灰色(★5 がなければ暗い灰色)
                let any_b1 = its.iter().any(|it| it.pred.as_ref().map(|p| p.yellow > 0).unwrap_or(false));
                t.draw(fb, 186.0, yf, &s5, 13.0, if any_b1 { HI } else if n5 > 0 { STAR } else { DIM });
                let marked = its.iter().filter(|it| app.marks.contains(&race_key(&ymd, &it.race))).count();
                if marked > 0 {
                    t.draw_right(fb, fb.w as f32 - 4.0, yf, &format!("通知{marked}"), 13.0, HI);
                }
            }
            match day.results.as_ref().map(|_| tally(day, perms, None)) {
                Some(tl) if tl.races > 0 => {
                    footer(fb, t, &tl.line());
                }
                _ => {
                    footer(fb, t, "F↑X↓ Enter選択 Tab時間順 Yゲーム Z←C→日付 T今日 A明日");
                }
            }
        }
        Screen::Races | Screen::Detail => {
            let v = vs[app.venue_sel];
            if app.screen == Screen::Races {
                app.frozen_from = None;
            }
            let its = race_list_m(day, app.by_time, from_now(app, sod), app.only_b1, Some(v), mac_filter(app, perms));
            app.race_sel = app.race_sel.min(its.len().saturating_sub(1));
            let vname = venue_name(v);
            if app.screen == Screen::Races {
                let title = if app.by_time && app.only_mac {
                    format!("マクロ {dlabel}")
                } else if app.by_time && app.only_b1 {
                    format!("黄色の★ {dlabel}")
                } else if app.by_time && app.upcoming && app.day_ofs == 0 {
                    format!("これから {dlabel}")
                } else if app.by_time {
                    format!("時間順 {dlabel}")
                } else {
                    format!("{vname} {dlabel}")
                };
                header(fb, t, app, &title);
                const ROW: i32 = 17;
                let rows = 8usize;
                if app.race_sel < app.scroll {
                    app.scroll = app.race_sel;
                }
                if app.race_sel >= app.scroll + rows {
                    app.scroll = app.race_sel + 1 - rows;
                }
                for (i, it) in its.iter().enumerate().skip(app.scroll).take(rows) {
                    let y = 18 + (i - app.scroll) as i32 * ROW;
                    if i == app.race_sel {
                        theme::selected(fb, y, ROW);
                    } else if app.mac_on && app.mac.actions.mark && mac_match(&app.mac, it, perms) {
                        // マクロに当てはまるレースの印: 行の地の色
                        fb.rect(0, y, fb.w as i32, ROW, MAC_BG);
                    }
                    let yf = y as f32;
                    // 場ごとの一覧は R・時刻・★・4艇、時間順の一覧は 時刻・場・R・★・4艇 の並び
                    let (x_star, x_boat, x_mark) = if app.by_time { (120.0, 183.0, 248.0) } else { (86.0, 150.0, 216.0) };
                    if app.by_time {
                        t.draw(fb, theme::LANE, yf, &it.race.deadline, 13.0, FG);
                        t.draw(fb, 54.0, yf, venue_name(it.race.venue), 13.0, FG);
                        t.draw_right(fb, 117.0, yf, &format!("{}R", it.race.rno), 13.0, FG);
                    } else {
                        t.draw_right(fb, 40.0, yf, &format!("{}R", it.race.rno), 13.0, FG);
                        t.draw(fb, 46.0, yf, &it.race.deadline, 13.0, FG);
                    }
                    match &it.pred {
                        Some(p) => {
                            let (sc, col) = star_cell(p);
                            t.draw(fb, x_star, yf, &sc, 12.0, col);
                            for (k, &b) in p.four.iter().enumerate() {
                                theme::flag(fb, t, x_boat as i32 + k as i32 * 16, y + 2, b as u32 + 1);
                            }
                        }
                        None => {
                            t.draw(fb, x_star, yf, "予想なし", 12.0, DIM);
                        }
                    }
                    if app.marks.contains(&race_key(&ymd, &it.race)) {
                        t.draw(fb, x_mark, yf, "通知", 13.0, HI);
                    }
                    let res = day.results.as_ref().and_then(|m| m.get(&(it.race.venue, it.race.rno)));
                    if let Some(r) = res {
                        let (txt, c) = result_mark(perms, it.pred.as_ref(), r);
                        t.draw_right(fb, fb.w as f32 - 4.0, yf, &txt, 13.0, c);
                    } else if app.day_ofs == 0 {
                        let left = deadline_sec(&it.race).unwrap_or(0) - sod;
                        let c = if left < 180 { RED } else if left < 300 { HI } else { FG };
                        t.draw_right(fb, fb.w as f32 - 4.0, yf, &fmt_left(left), 13.0, c);
                    }
                }
                if its.is_empty() {
                    let msg = if app.only_mac {
                        "マクロに当てはまるレースはありません"
                    } else if app.only_b1 {
                        "黄色の★のレースはありません"
                    } else {
                        "これから出るレースはありません"
                    };
                    t.draw(fb, 8.0, 60.0, msg, 14.0, FG);
                }
                // 結果のある日は、この一覧のレースの成績(会場一覧と同じ形)
                let tl = tally_items(day, perms, &its, app.only_mac && app.mac_on && app.mac.uses_late());
                if tl.races > 0 {
                    footer(fb, t, &tl.line());
                } else {
                    let plain = if app.by_time {
                        "F↑X↓ Enter詳細 Tab切替 S通知 Gマクロ Yゲーム Z←C→日付 T今日"
                    } else {
                        "F↑X↓ Enter詳細 Tab時間順 S通知 Gマクロ Yゲーム Z←C→日付 T今日"
                    };
                    footer(fb, t, plain);
                }
            } else if let Some(it) = its.get(app.race_sel) {
                let res = day.results.as_ref().and_then(|m| m.get(&(it.race.venue, it.race.rno)));
                let dp = direct_pred(it, store, &ymd, perms);
                let page_scr = store.before.get(&format!("{ymd}-{}-{}", it.race.venue, it.race.rno)).and_then(|b| b.info.as_ref()).map(|i| i.missing()).unwrap_or_default();
                let od = store.odds.get(&format!("{ymd}-{}-{}", it.race.venue, it.race.rno));
                draw_detail(fb, t, app, &ymd, it, res, sod, pr, perms, venue_name(it.race.venue), dp, &page_scr, od);
            }
        }
        Screen::Help | Screen::Settings | Screen::Notify | Screen::About | Screen::Macro | Screen::MacroLoad | Screen::MacroShare | Screen::Before | Screen::Sim | Screen::GameMenu | Screen::Game | Screen::Quiz => {}
    }
    draw_banner(fb, t, app);
}

/// 下に出す知らせ(10 秒。暗い間に来た通知は、次にキーを押すまで)。
fn draw_banner(fb: &mut Fb, t: &Text, app: &App) {
    if let Some((msg, at)) = &app.banner {
        if app.banner_hold || at.elapsed() < Duration::from_secs(10) {
            let y = fb.h as i32 - 32;
            fb.rect(0, y, fb.w as i32, 32, HI);
            t.draw(fb, 4.0, y as f32 + 6.0, msg, 16.0, BG);
        }
    }
}

#[derive(Default)]
struct Tally {
    races: u32,
    line_hits: u32,
    line_ret: f64,
    box_hits: u32,
    box_ret: f64,
    /// 結果のあるレースの、本線の的中確率の合計(実際の的中率と比べるために出す)。
    p_sum: f64,
    /// 厳選のあるレースの数、そのうち厳選が当たったレースの数、厳選の買い目の数と払戻(100 円ごと)。
    pick_races: u32,
    pick_hits: u32,
    pick_tickets: u32,
    pick_ret: f64,
}

impl Tally {
    /// 画面下の成績の行。本線、ボックス、厳選(厳選のあるレースがなければ「該当なし」)。
    fn line(&self) -> String {
        let mut s = format!(
            "本線 的中{}/{} 回収{:.0}%  ボックス 的中{}/{} 回収{:.0}%",
            self.line_hits, self.races, self.line_ret / (6.0 * self.races as f64) * 100.0,
            self.box_hits, self.races, self.box_ret / (24.0 * self.races as f64) * 100.0
        );
        if self.pick_tickets > 0 {
            s.push_str(&format!("  厳選 的中{}/{} 回収{:.0}%", self.pick_hits, self.pick_races, self.pick_ret / self.pick_tickets as f64 * 100.0));
        } else {
            // 黄色の★の一覧のように、厳選のあるレースが少ない一覧でも、項目が消えて見えないようにする
            s.push_str("  厳選 該当なし");
        }
        s
    }
}

/// 本線とボックスの 1 日分(または 1 会場分)の結果。1 点 100 円。
fn tally(day: &Day, perms: &[[usize; 3]], venue: Option<u32>) -> Tally {
    let its: Vec<&Item> = day.items.iter().filter(|it| venue.map(|v| it.race.venue == v).unwrap_or(true)).collect();
    tally_items(day, perms, &its, false)
}

/// 一覧のレース(会場、時刻順のレース、黄色の★、マクロ)についても同じ。
/// `direct`: 直前情報を使うマクロの一覧。買う予想は直前の予想なので、直前の予想(なければ前日の予想)で数える。
fn tally_items(day: &Day, perms: &[[usize; 3]], its: &[&Item], direct: bool) -> Tally {
    let mut tl = Tally::default();
    let Some(res) = &day.results else { return tl };
    for it in its.iter().copied() {
        let pred = if direct { it.late.as_ref().and_then(|l| l.pred.as_ref()).or(it.pred.as_ref()) } else { it.pred.as_ref() };
        let (Some(p), Some(r)) = (pred, res.get(&(it.race.venue, it.race.rno))) else { continue };
        let bx = model::box_combos(perms, &p.four);
        tl.races += 1;
        tl.p_sum += p.p_line;
        tl.line_ret += model::settle(perms, &p.line, r);
        tl.box_ret += model::settle(perms, &bx, r);
        let picks = model::picks(p);
        if !picks.is_empty() {
            tl.pick_races += 1;
            tl.pick_tickets += picks.len() as u32;
            tl.pick_ret += model::settle(perms, &picks, r);
            if !r.void {
                if let Some(c) = r.combo {
                    tl.pick_hits += picks.iter().any(|&i| perms[i] == c) as u32;
                }
            }
        }
        if !r.void {
            if let Some(c) = r.combo {
                tl.line_hits += p.line.iter().any(|&i| perms[i] == c) as u32;
                tl.box_hits += bx.iter().any(|&i| perms[i] == c) as u32;
            }
        }
    }
    tl
}

/// "1-2-4 ◎" 形式の文字列。◎ は本線的中、○ はボックス的中、× ははずれ。
fn result_mark(perms: &[[usize; 3]], p: Option<&Prediction>, r: &data::RaceResult) -> (String, u16) {
    const DIM: u16 = theme::PALE;
    if r.void {
        return ("返還".into(), DIM);
    }
    let Some(c) = r.combo else { return ("結果なし".into(), DIM) };
    let txt = format!("{}-{}-{}", c[0] + 1, c[1] + 1, c[2] + 1);
    let Some(p) = p else { return (txt, FG) };
    if p.line.iter().any(|&i| perms[i] == c) {
        (format!("{txt} ◎{}円", r.yen), HI)
    } else if p.four.iter().filter(|j| c.contains(j)).count() == 3 {
        (format!("{txt} ○{}円", r.yen), GREEN)
    } else {
        (format!("{txt} ×"), DIM)
    }
}

/// 直前情報の画面: 艇ごとの 展示タイム・チルト・体重・スタート展示(並びと ST)・部品交換と、水面気象。
/// 再取得まで、あと何秒か(待ちがなければ None)。画面を描くたびに数え直すので、カウントダウンになる。
fn wait_left(st: Option<&BeforeState>) -> Option<u64> {
    let until = st?.wait_until?;
    let left = until.checked_duration_since(Instant::now())?;
    Some(left.as_secs() + 1)
}

fn draw_before(fb: &mut Fb, t: &Text, app: &App, store: &Store) {
    const DIM: u16 = theme::PALE;
    let Some((ymd, venue, rno, vname)) = app.before_race.as_ref() else { return };
    header(fb, t, app, &format!("直前情報 {vname} {rno}R"));
    let key = format!("{ymd}-{venue}-{rno}");
    let st = store.before.get(&key);
    let Some(info) = st.and_then(|s| s.info.as_ref()) else {
        let msg = match (st, wait_left(st)) {
            (_, Some(n)) => format!("あと{n}秒で再取得できます"),
            (Some(s), _) if s.pending => s.note.clone().unwrap_or_else(|| "取得中…".to_string()),
            (Some(s), _) => s.note.clone().unwrap_or_else(|| "取得できませんでした".into()),
            (None, _) => "取得を待っています".to_string(),
        };
        let busy = wait_left(st).is_none() && st.is_none_or(|s| s.pending);
        if busy {
            theme::waiting(fb, t, &msg, spin_secs());
        } else {
            t.draw(fb, 8.0, 56.0, &msg, 14.0, FG);
        }
        footer(fb, t, "R 再取得  E 展開  Esc 戻る");
        if busy {
            FOOT_SCROLL.store(true, Ordering::Relaxed); // 艇が回る間は、細かく描き直す
        }
        return;
    };
    // 見出し
    let h = 12.0;
    for (x, s) in [(24.0, "展示"), (62.0, "チルト"), (104.0, "体重"), (146.0, "進入"), (186.0, "ST"), (222.0, "部品交換")] {
        t.draw(fb, x, 17.0, s, h, DIM);
    }
    for (i, b) in info.boats.iter().enumerate().take(6) {
        let y = 30 + i as i32 * 15;
        theme::entry_row(fb, y - 1, fb.w as i32, 15, (b.frame as usize).clamp(1, 6) - 1, i % 2 == 0);
        theme::flag(fb, t, 6, y, b.frame as u32);
        let yf = y as f32 - 1.0;
        let f1 = |v: Option<f64>, d: usize| v.map(|x| format!("{x:.d$}")).unwrap_or_else(|| "-".into());
        t.draw(fb, 24.0, yf, &f1(b.et, 2), 12.0, FG);
        t.draw(fb, 62.0, yf, &f1(b.tilt, 1), 12.0, FG);
        t.draw(fb, 104.0, yf, &f1(b.weight, 1), 12.0, FG);
        // スタート展示: この艇が、展示で何番目に並んだか(コース)と、ST
        if let Some(se) = info.start_exh.iter().find(|x| x.boat == b.frame) {
            t.draw(fb, 150.0, yf, &se.course.to_string(), 12.0, if se.course == b.frame { FG } else { HI });
            let st = match (se.flag, se.st) {
                (Some(f), Some(v)) => format!("{f}.{:02.0}", v.abs() * 100.0),
                (None, Some(v)) => format!(".{:02.0}", v * 100.0),
                _ => "-".into(),
            };
            t.draw(fb, 186.0, yf, &st, 12.0, if se.flag.is_some() { RED } else { FG });
        }
        let parts = b.parts.join(",");
        t.draw(fb, 222.0, yf, &parts.chars().take(8).collect::<String>(), 11.0, if parts.is_empty() { DIM } else { HI });
    }
    // 水面気象
    let w = &info.weather;
    let f = |v: Option<f64>, u: &str| v.map(|x| format!("{x:.0}{u}")).unwrap_or_else(|| "-".into());
    let wline = format!("{} 風{} 波{} 気温{}", w.weather.as_deref().unwrap_or("-"), f(w.wind, "m"), f(w.wave, "cm"), f(w.air_temp, "℃"));
    t.draw(fb, 4.0, 124.0, &wline, 12.0, FG);
    let age = st.and_then(|s| s.at).map(|a| a.elapsed().as_secs() / 60);
    let note = match wait_left(st) {
        Some(n) => Some(format!("あと{n}秒で再取得できます  E 展開  Esc 戻る")),
        None => st.and_then(|s| s.note.clone()),
    };
    let foot = match (note, age) {
        (Some(n), _) => n,
        (None, Some(m)) => format!("{}分前に取得  R 再取得  E 展開  Esc 戻る", m),
        _ => "R 再取得  E 展開  Esc 戻る".into(),
    };
    footer(fb, t, &foot);
}

/// 展示タイムが 6 艇ぶんそろった直前情報か(展示の前に取ると、展示タイムが空)。
fn direct_complete(d: &sim::Direct) -> bool {
    d.missing.len() <= 3 && (0..6).all(|j| d.missing.contains(&j) || d.et[j].is_some())
}

/// 直前版の予想: 展示タイムがそろった直前情報があるとき、前日までの特徴に、展示のあとの特徴(展示タイム、風と波、進入、チルト、整備、風向)を足して出す。
/// 黄色の★の判定は、前日の予想のまま。
fn direct_pred(it: &Item, store: &Store, ymd: &str, perms: &[[usize; 3]]) -> Option<model::Prediction> {
    let key = format!("{ymd}-{}-{}", it.race.venue, it.race.rno);
    let d = direct_of(store, &key)?;
    let mut p = direct_pred_from(it.x.as_ref()?, &d, perms)?;
    model::params_direct().restar(&mut p, &it.race.name, it.race.venue, it.race.rno, d.wave);
    // 安定板を使うレースは、直前の予想も灰色の★(前日の予想と同じ)
    if store.before.get(&key).and_then(|b| b.info.as_ref()).is_some_and(|i| i.weather.stabilizer) {
        p.yellow = 0;
    }
    Some(p)
}

fn direct_pred_from(x: &[[f64; model::NF]; 6], d: &sim::Direct, perms: &[[usize; 3]]) -> Option<model::Prediction> {
    let (ex, _) = direct_ex(d)?;
    let mut p = model::predict_direct(perms, x, &ex);
    if !d.missing.is_empty() {
        p = model::select(model::params_direct(), perms, p.p.clone(), &d.missing);
    }
    Some(p)
}

/// 直前版の予想と同じ、展示のあとの項目と進入(直前情報がそろわないときは None)。
fn direct_ex(d: &sim::Direct) -> Option<([[f64; model::NX]; 6], [usize; 6])> {
    if !direct_complete(d) {
        return None;
    }
    let course = d.course.unwrap_or([1, 2, 3, 4, 5, 6]);
    // 欠場の艇の展示タイムは、いる艇の平均で埋めて予想し、あとでその艇を外す
    let present: Vec<f64> = (0..6).filter(|j| !d.missing.contains(j)).filter_map(|j| d.et[j]).collect();
    let mean = present.iter().sum::<f64>() / present.len().max(1) as f64;
    let mut et = d.et;
    for &j in &d.missing {
        et[j] = Some(mean);
    }
    let mut more = d.more.clone();
    more.tilt = d.tilt;
    Some((model::direct_extra(&et, d.wind, d.wave, &course, &more), course))
}

/// 展開シミュレータの画面の状態を、レースの番組表と期別成績から作る(艇が 6 艇そろわないときは None)。
fn sim_ctx_for(it: &Item, ymd: &str) -> Option<SimCtx> {
    if !it.race.complete() {
        return None;
    }
    let b: Vec<&data::Boat> = it.race.boats.iter().flatten().collect();
    let arr = |f: &dyn Fn(&data::Boat) -> f64| -> [f64; 6] { std::array::from_fn(|j| f(b[j])) };
    let base = sim::Input::pre_day(arr(&|x| x.nw), arr(&|x| x.lw), arr(&|x| x.motor2), arr(&|x| x.boat2), it.avg_st);
    Some(SimCtx {
        key: format!("{ymd}-{}-{}", it.race.venue, it.race.rno),
        ymd: ymd.to_string(),
        venue: it.race.venue,
        rno: it.race.rno,
        vname: venue_name(it.race.venue).to_string(),
        pred: it.pred.clone(),
        x: it.x,
        sess: sim::Session::new(base),
        from_stage: 0,
        moved_at: Instant::now() - Duration::from_secs(5),
    })
}

/// 取れている直前情報から、シミュレータの入力にする分を作る。
fn direct_of(store: &Store, key: &str) -> Option<sim::Direct> {
    if let Some(i) = store.before.get(key).and_then(|b| b.info.as_ref()) {
        return Some(direct_of_info(i));
    }
    direct_of_result(store, key)
}

/// 直前情報のページを取っていないレースでも、結果のファイル(K)がある(終わった)レースは、配信の表の直前情報
/// (締切前に公表された進入・風・波)と、結果のファイルの展示タイム(直前情報と同じ値)から、直前情報を作る。チルトはない。
fn direct_of_result(store: &Store, key: &str) -> Option<sim::Direct> {
    let mut p = key.split('-');
    let ymd = p.next()?;
    let venue: u32 = p.next()?.parse().ok()?;
    let rno: u32 = p.next()?.parse().ok()?;
    direct_from_result(store.days.get(ymd)?.results.as_ref()?.get(&(venue, rno))?, store.pv.get(key))
}

/// 結果のファイルの展示タイムと、締切前に公表された直前情報(`pv`)から、終わったレースの直前情報を作る。
/// 結果のファイルの進入(本番の進入)・風・波はレースのあとの値なので使わない。`pv` がなければ作らない。
fn direct_from_result(r: &data::RaceResult, pv: Option<&data::PreView>) -> Option<sim::Direct> {
    let pv = pv?;
    let missing: Vec<usize> = (0..6).filter(|&j| r.et[j].is_none()).collect();
    if missing.len() > 3 {
        return None;
    }
    let mut d = sim::Direct { wind: pv.wind, wave: pv.wave, et: r.et, tilt: pv.tilt, missing, ..Default::default() };
    d.more = model::DirectMore { tilt: pv.tilt, nparts: pv.nparts, major: pv.major, newprop: pv.newprop, wdir: pv.wdir };
    // スタート展示の進入。分からない艇(欠場など)には、空いているコースを順に当てる
    let mut c: [usize; 6] = std::array::from_fn(|j| pv.course[j] as usize);
    let mut free: Vec<usize> = (1..=6usize).filter(|k| !c.contains(k)).collect();
    free.reverse();
    for x in c.iter_mut().filter(|x| **x == 0) {
        *x = free.pop().unwrap_or(0);
    }
    let mut sorted = c;
    sorted.sort();
    if sorted == [1, 2, 3, 4, 5, 6] {
        d.course = Some(c);
    }
    Some(d)
}

fn direct_of_info(info: &before::BeforeInfo) -> sim::Direct {
    let mut d = sim::Direct { wind: info.weather.wind, wave: info.weather.wave, missing: info.missing(), ..Default::default() };
    d.more.wdir = info.weather.wind_dir_code;
    for b in info.boats.iter().filter(|b| (1..=6).contains(&b.frame)) {
        let j = b.frame as usize - 1;
        d.et[j] = b.et;
        d.tilt[j] = b.tilt;
        d.more.set_parts(j, &b.parts);
        d.more.newprop[j] = b.propeller.as_deref() == Some("新");
    }
    let mut c = [0usize; 6];
    for x in &info.start_exh {
        if (1..=6).contains(&x.boat) && (1..=6).contains(&x.course) {
            c[x.boat as usize - 1] = x.course as usize;
        }
    }
    // 欠場が 1 艇なら、その艇を最後のコースに置いて、6 艇ぶんにする
    if d.missing.len() == 1 && c.iter().enumerate().all(|(j, &k)| (j == d.missing[0]) == (k == 0)) {
        c[d.missing[0]] = 6;
    }
    let mut sorted = c;
    sorted.sort();
    if sorted == [1, 2, 3, 4, 5, 6] {
        d.course = Some(c);
    }
    d
}

/// 直前情報から、マクロの直前情報の項目に使う値を作る(直前の予想は、6 艇の展示タイムがそろったときだけ)。
fn make_late(it: &Item, info: &before::BeforeInfo, seq: u32, perms: &[[usize; 3]]) -> macros::Late {
    late_from(it, direct_of_info(info), info.weather.stabilizer, seq, perms)
}

/// 結果のファイルから作った直前情報の目印(取り直しの回数とは別)。
const RESULT_SEQ: u32 = u32::MAX;

fn late_from(it: &Item, d: sim::Direct, stab: bool, seq: u32, perms: &[[usize; 3]]) -> macros::Late {
    let changed = d.course.is_some_and(|c| c.iter().enumerate().any(|(j, &k)| k != j + 1));
    let pred = it.x.as_ref().and_then(|x| direct_pred_from(x, &d, perms)).map(|mut p| {
        model::params_direct().restar(&mut p, &it.race.name, it.race.venue, it.race.rno, d.wave);
        if stab {
            p.yellow = 0;
        }
        p
    });
    macros::Late { done: direct_complete(&d), et: d.et, wind: d.wind, wave: d.wave, stab, changed, pred, ev: None, seq }
}

#[allow(clippy::needless_range_loop)]
/// 展開シミュレータ。スタート → 1M → 2M → ゴールの 4 つの場面を、水面の上に並べる。
fn draw_sim(fb: &mut Fb, t: &Text, app: &App, store: &Store) {
    const DIM: u16 = theme::PALE;
    let Some(cx) = app.sim.as_ref() else { return };
    header(fb, t, app, &format!("展開ボード {} {}R", cx.vname, cx.rno));
    let sess = &cx.sess;
    let d = direct_of(store, &cx.key);
    let inp = sess.input(d.as_ref());
    let mut o = sim::simulate(&inp);
    // 展示のあとの直前情報がそろっていれば、直前版の予想(「もし」の 2着・3着の強さの元)
    let dpred = if sess.use_direct { cx.x.as_ref().and_then(|x| d.as_ref().and_then(|d| direct_pred_from(x, d, sim::perms()))) } else { None };
    // 進入や ST を手で変えていなければ、決まり手の割合と「もし」の割合は、直前版の予想の展開の確率(dev.rs)にする
    if sess.use_direct && !sess.edited() {
        if let (Some(x), Some(d)) = (cx.x.as_ref(), d.as_ref()) {
            if let Some((ex, course)) = direct_ex(d) {
                o.dev = Some(dev::of_direct(x, &ex, cx.venue as usize, &course, &d.missing));
            }
        }
    }
    let pred_eff = dpred.as_ref().or(cx.pred.as_ref());
    // 何を元にした予想か(直前情報は、取ってから何分たったかも)
    let mode = if o.direct {
        match store.before.get(&cx.key).and_then(|b| b.at) {
            Some(at) => format!("直前情報{}分前", at.elapsed().as_secs() / 60),
            None => "直前情報".to_string(),
        }
    } else {
        "前日の予想".to_string()
    };
    // 場面の見出し(いまの場面を黄色)
    let tabs = ["スタート", "1M", "2M", "ゴール", "もし", "事故"];
    let mut x = 3.0;
    for (i, name) in tabs.iter().enumerate() {
        x = t.draw(fb, x, 15.0, name, 12.0, if i == sess.stage { HI } else { DIM }) + 8.0;
    }
    let what = ["ST(線は10〜90%の幅)", "最も多い展開(王冠は先頭)", "向正面の伸び足の順(伸1が最も伸びる)", "1着の確率(線は順位の幅)", "展開の可能性", "事故の可能性"][sess.stage];
    t.draw_right(fb, 318.0, 15.0, what, 11.0, DIM);
    if sess.stage == STAGE_IF {
        draw_if(fb, t, &inp, pred_eff, &o);
        sim_bottom(fb, t, sess, &o, false, &mode);
        return;
    }
    if sess.stage == STAGE_RISK {
        draw_risk(fb, t, &inp, &o);
        sim_bottom(fb, t, sess, &o, false, &mode);
        return;
    }
    if matches!(sess.stage, 1 | 2) {
        draw_scene(fb, t, &inp, &o, sess);
        sim_bottom(fb, t, sess, &o, false, &mode);
        return;
    }
    // 水面(スタートとゴールの場面。艇はコースの順に上から並ぶ)
    let (top, lane) = (30, 17);
    board::water(fb, 0, top, lane * 6, 0.0);
    for l in 1..6 {
        for x in 0..320 {
            fb.blend(x, top + lane * l, LINE, 0.35);
        }
    }
    let line_x = 236.0_f32;
    if sess.stage == 0 {
        for st in [0.05_f32, 0.10, 0.15, 0.20, 0.25] {
            let gx = (line_x - 340.0 * st) as i32;
            for yy in (top..top + lane * 6).step_by(4) {
                fb.rect(gx, yy, 1, 2, LINE);
            }
        }
        fb.rect(line_x as i32, top, 2, lane * 6, FG);
    } else {
        // ゴールのライン(白黒の市松)
        for yy in (top..top + lane * 6).step_by(4) {
            fb.rect(GOAL_X, yy, 3, 4, if (yy - top) / 4 % 2 == 0 { FG } else { BG });
        }
    }
    // 艇の先端は、左端から 19 ほど右
    // 平均順位がいちばん良い艇(いる艇のうち)を、線に届く位置にして、ほかの艇は順位の差ぶん左に置く
    let best = (0..6).filter(|&i| !inp.absent[i]).map(|i| o.rank[2][i]).fold(f64::MAX, f64::min).min(6.0);
    let rank_x = |r: f64| -> f32 { GOAL_X as f32 - 19.0 - (r as f32 - best as f32) * 42.0 };
    let x_at = |stage: usize, i: usize| -> f32 {
        if stage == 0 {
            (line_x - 340.0 * o.st[i] as f32).clamp(16.0, 300.0) - 7.0
        } else {
            rank_x(o.rank[2][i])
        }
    };
    let moving = sess.stage != cx.from_stage && matches!(cx.from_stage, 0 | 3) && cx.moved_at.elapsed() < Duration::from_millis(600);
    let k = if moving { cx.moved_at.elapsed().as_secs_f32() / 0.6 } else { 1.0 };
    let ease = k * k * (3.0 - 2.0 * k);
    let from_stage = if matches!(cx.from_stage, 0 | 3) { cx.from_stage } else { sess.stage };
    for i in 0..6 {
        if inp.absent[i] {
            continue;
        }
        let c = inp.course[i];
        let y = top + lane * (c as i32 - 1);
        let typed = inp.st[i].is_some();
        let target = x_at(sess.stage, i);
        let px = if moving { x_at(from_stage, i) + (target - x_at(from_stage, i)) * ease } else { target };
        let mut label = String::new();
        let mut lcol = FG;
        if !moving {
            if sess.stage == 0 {
                let st = o.st[i];
                if !typed {
                    let (lo, hi) = ((line_x - 340.0 * o.st_hi[i] as f32).clamp(16.0, 300.0), (line_x - 340.0 * o.st_lo[i] as f32).clamp(16.0, 300.0));
                    fb.rect(lo as i32, y + 14, (hi - lo).max(1.0) as i32, 1, PALE);
                }
                label = if st < 0.0 { format!("F.{:02.0}", -st * 100.0) } else { format!(".{:02.0}", st * 100.0) };
                lcol = if st < 0.0 { RED } else if typed { HI } else { PALE };
            } else {
                let (lo, hi) = (rank_x(o.rank_hi[2][i]), rank_x(o.rank_lo[2][i]));
                fb.rect(lo as i32 + 6, y + 15, ((hi - lo).max(1.0)) as i32, 1, PALE);
                label = format!("{:.0}%", o.win[i] * 100.0);
                lcol = if o.order(2)[0] == i { HI } else { FG };
            }
        }
        let bx = px as i32;
        let (mx, my) = (bx as f32 + 9.0, y as f32 + 8.5);
        board::wake(fb, |k| (mx - 10.0 - 46.0 * k, my + 1.0));
        board::boat(fb, mx, my, 0.0, i);
        board::number(fb, t, mx - 17.0, my, i);
        if i == sess.sel {
            for (rx, ry, rw, rh) in [(bx - 2, y + 1, 21, 1), (bx - 2, y + 16, 21, 1), (bx - 2, y + 1, 1, 16), (bx + 18, y + 1, 1, 16)] {
                fb.rect(rx, ry, rw, rh, HI);
            }
        }
        if !label.is_empty() {
            // ゴールの場面は、艇が線に届くので、確率は艇の左に出す
            let lx = if sess.stage == 0 { line_x + 6.0 } else { px - 16.0 - t.width(&label, 11.0) };
            t.draw(fb, lx, y as f32 + 2.0, &label, 11.0, lcol);
        }
        if sess.stage == 0 && !moving && c != i + 1 {
            t.draw(fb, 1.0, y as f32 + 2.0, &format!("{c}C"), 10.0, HI);
        }
    }
    sim_bottom(fb, t, sess, &o, moving, &mode);
}

/// 1M・2M の場面: 展開ボード。ブイを回る周回コースの上に、想定の展開の艇を置く。
/// 艇はコースごとの道すじ(ブイを中心にした円弧と直線)の上にいて、向きは道すじの接線。
/// 距離は、円弧の長さを内の艇と同じ角度の進み方にそろえて測る(同じ距離なら、並んで回っている)。
/// 先頭の艇がブイに入る手前(1M は円弧に入って少し回ったところ)の瞬間で、後ろの艇は同じ時間だけ遅れた位置にいる。
#[allow(clippy::needless_range_loop)]
fn draw_scene(fb: &mut Fb, t: &Text, inp: &sim::Input, o: &sim::Output, sess: &sim::Session) {
    use std::f32::consts::PI;
    board::water(fb, 0, 30, 102, 0.0);
    let sc = &o.scene;
    let stage = sess.stage;
    let order = if stage == 1 { &sc.order1m } else { &sc.order2m };
    let (bx1, bx2, by) = (250.0_f32, 72.0_f32, 81.0_f32);
    let r_ref = 12.0_f32; // 一番内のコースの半径(距離をそろえる基準)
    // 半径 r の艇の道すじ: 下の直線(右へ)→ 1M の円弧 → 上の直線(左へ)→ 2M の円弧 → 下の直線
    let path = |r: f32| -> Vec<(f32, f32)> {
        let mut v = vec![(36.0, by + r), (bx1, by + r)];
        for j in 1..=12 {
            let f = PI * j as f32 / 12.0;
            v.push((bx1 + r * f.sin(), by + r * f.cos()));
        }
        v.push((bx2, by - r));
        for j in 1..=12 {
            let f = PI * j as f32 / 12.0;
            v.push((bx2 - r * f.sin(), by - r * f.cos()));
        }
        v.push((bx1 - 40.0, by + r));
        v
    };
    let seg = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    // 線分 k の、そろえた長さ(円弧は r_ref / r 倍)
    let eff = |pts: &[(f32, f32)], r: f32, k: usize| -> f32 {
        let l = seg(pts[k], pts[k + 1]);
        if (1..=12).contains(&k) || (14..=25).contains(&k) {
            l * r_ref / r
        } else {
            l
        }
    };
    let along = |pts: &[(f32, f32)], r: f32, d: f32| -> (f32, f32) {
        let mut left = d.max(0.0);
        for k in 0..pts.len() - 1 {
            let l = eff(pts, r, k);
            if left <= l || l == 0.0 {
                let u = if l == 0.0 { 0.0 } else { left / l };
                return (pts[k].0 + (pts[k + 1].0 - pts[k].0) * u, pts[k].1 + (pts[k + 1].1 - pts[k].1) * u);
            }
            left -= l;
        }
        *pts.last().unwrap_or(&(0.0, 0.0))
    };
    let len_to = |pts: &[(f32, f32)], r: f32, idx: usize| -> f32 { (0..idx).map(|k| eff(pts, r, k)).sum() };
    // 艇ごとの回る半径。基本はコースの順(内ほど小さい)で、1M は決まり手によって変わる
    //   逃げ: 先頭の 1 コースが小さく回る / 差し: 先頭が内側に切れ込み、すぐ内の艇は外へふくらむ
    //   まくり: 先頭が外を大きく回って前に出る / まくり差し: 先頭が内に切れ込み、内の艇は外へふくらむ
    let base_r = |c: usize| r_ref + 6.5 * (c as f32 - 1.0);
    let lead = sc.leader;
    let c_lead = inp.course[lead];
    let rr: [f32; 6] = std::array::from_fn(|i| {
        let c = inp.course[i];
        let r = base_r(c);
        let r = if stage != 1 {
            r
        } else {
            match (sc.kim, i == lead) {
                (1, true) | (3, true) => base_r(1),
                (1, false) if c + 1 == c_lead => r + 9.0,
                (3, false) if c < c_lead => r + 9.0,
                (2, true) => r + 5.0,
                _ => r,
            }
        };
        r.min(45.0)
    });
    // スタートで遅れた艇は、その分(0.01 秒で約 1.5px)だけ後ろになる
    let st_lag = |i: usize| -> f32 { (154.0 * (o.st[i] - o.st[lead]).max(0.0) as f32).min(40.0) };
    let lead_path = path(rr[lead]);
    // 先頭の艇の位置: 1M は円弧に入って少し回ったところ(決まり手の違いが見える)、2M は上の直線の終わり
    let mut d_lead = if stage == 1 { len_to(&lead_path, rr[lead], 1) + 0.4 * PI * r_ref } else { len_to(&lead_path, rr[lead], 14) - 16.0 };
    if stage == 1 && sc.kim == 2 {
        d_lead += 10.0; // まくりは、内の艇より前に出る
    }
    let gap = 19.0; // 1 つ後ろの艇との距離(艇の長さより少し長く)
    // ブイ(1M は右、2M は左)
    let bb = if stage == 1 { bx1 } else { bx2 };
    // 艇: 道すじの上の位置と、道すじの向き。画面の奥から描く
    let mut boats: Vec<(usize, f32, f32, f32)> = vec![];
    let mut crown: Option<(f32, f32)> = None;
    for i in 0..6 {
        if inp.absent[i] {
            continue;
        }
        let pos = order.iter().position(|&b| b == i).unwrap_or(0) as f32;
        let pts = path(rr[i]);
        let d = (d_lead - gap * pos - if i == lead { 0.0 } else { st_lag(i) }).max(0.0);
        let (x, y) = along(&pts, rr[i], d);
        let (a, b) = (along(&pts, rr[i], d - 3.0), along(&pts, rr[i], d + 3.0));
        board::wake(fb, |k| along(&pts, rr[i], d - 9.0 - 26.0 * k));
        boats.push((i, x, y, (a.1 - b.1).atan2(b.0 - a.0)));
    }
    boats.sort_by(|p, q| p.2.total_cmp(&q.2));
    let mut marked = false;
    for &(i, x, y, ang) in &boats {
        if !marked && y >= by {
            board::mark(fb, bb as i32, by as i32 + 4);
            marked = true;
        }
        board::boat(fb, x, y, ang, i);
    }
    if !marked {
        board::mark(fb, bb as i32, by as i32 + 4);
    }
    for &(i, x, y, _) in &boats {
        // 番号は、ブイから見て艇の外側に置く。水面の端に収まらない艇は、内側に置く
        let far = (x - bb).hypot(y - by).max(1.0);
        let (ox, oy) = if (y - by).abs() > rr[i] * 0.98 || (x - bb) * if stage == 1 { 1.0 } else { -1.0 } < 0.0 {
            (0.0, if y > by { 12.0 } else { -12.0 })
        } else {
            ((x - bb) / far * 13.0, (y - by) / far * 12.0)
        };
        let outside = (40.0..=126.0).contains(&(y + oy));
        let (nx, ny) = if outside { (x + ox, y + oy) } else { (x - 6.0, y - oy) };
        board::number(fb, t, nx, ny, i);
        if (stage == 1 && i == sc.leader) || (stage == 2 && i == sc.winner) {
            crown = Some((nx, ny));
        }
        if i == sess.sel {
            for (rx, ry, rw, rh) in [(-9.0, -7.0, 19, 1), (-9.0, 7.0, 19, 1), (-9.0, -7.0, 1, 15), (9.0, -7.0, 1, 15)] {
                fb.rect((x + rx) as i32, (y + ry) as i32, rw, rh, HI);
            }
        }
        if stage == 2 {
            // 向正面の伸び足の順(展示タイム、なければモーター)
            let rank = 1 + (0..6).filter(|&j| o.straight[j] > o.straight[i]).count();
            t.draw(fb, if outside { x - 8.0 } else { x + 1.0 }, y + 5.0, &format!("伸{rank}"), 9.0, PALE);
        }
    }
    // 番号の上の王冠(1M は先頭の艇、2M は 1着になる艇)
    if let Some((x, y)) = crown {
        let (x, y) = (x.round() as i32, (y.round() as i32 - 8).max(33));
        fb.rect(x - 4, y, 9, 2, HI);
        for dx in [-4, 0, 3] {
            fb.rect(x + dx, y - 2, 2, 2, HI);
        }
    }
    // 決まり手(暗い札)
    // 直前の予想があれば、決まり手の割合をそれにそろえる(下の行と「もし」と同じ数字にする)。
    // 先頭の艇がそのまま勝つ場面は、その艇の逃げ・差し・まくり・まくり差しで最も多いもの。抜かれる場面は抜き・恵まれ。
    let label = match o.dev.as_ref() {
        Some(dv) => {
            let w = sc.winner;
            let k = if sc.leader == sc.winner {
                (0..4).max_by(|&a, &b| dv.p[w][a].partial_cmp(&dv.p[w][b]).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0)
            } else {
                4
            };
            let name = if k < 4 { sim::KIM[k] } else { "抜き・恵まれ" };
            format!("{} {:.0}%", name, dv.p[w][k] * 100.0)
        }
        None => format!("{} {:.0}%", sim::KIM[sc.kim], sc.prob * 100.0),
    };
    let w = t.width(&label, 12.0) + 10.0;
    board::shade(fb, 3, 32, w as i32, 16, 0.6);
    t.draw(fb, 8.0, 32.0, &label, 12.0, HI);
}

/// 展開の「もし」: いちばん多い展開と、ほかの艇が 1着になる展開(外の艇の展開を含む)を、起きたときの 2着・3着の偏りと一緒に出す。
/// 可能性の試算で、予想の確率を変えるものではない。
fn draw_if(fb: &mut Fb, t: &Text, inp: &sim::Input, pred: Option<&model::Prediction>, o: &sim::Output) {
    const DIM: u16 = theme::PALE;
    let base: &[f64] = pred.map(|p| &p.p[..]).unwrap_or(&o.tri[..]);
    let all = sim::branches(inp, o, base);
    let picked = sim::pick_branches(inp, &all);
    let perms = sim::perms();
    let names = |v: &[(usize, f64)]| -> String { v.iter().take(2).map(|(j, p)| format!("{}号艇{:.0}%", j + 1, p * 100.0)).collect::<Vec<_>>().join(" ") };
    for (i, b) in picked.iter().enumerate() {
        let y = 30 + i as i32 * 25;
        theme::flag(fb, t, 2, y + 1, b.winner as u32 + 1);
        let tag = if i == 0 { "最も多い" } else { "もし" };
        let p = if b.prob < 0.1 { format!("{:.1}%", b.prob * 100.0) } else { format!("{:.0}%", b.prob * 100.0) };
        let col = if i == 0 { FG } else if inp.course[b.winner] >= 4 { ORANGE } else { HI };
        // 直前版の予想の展開の確率では、抜きと恵まれを分けていない
        let kname = if o.dev.is_some() && b.kim == 4 { "抜き・恵まれ" } else { sim::KIM[b.kim] };
        t.draw(fb, 20.0, y as f32, &format!("{tag} {}号艇が{kname} {p}", b.winner + 1), 12.0, col);
        if let Some(&(idx, cp)) = b.combos.first() {
            let c = perms[idx];
            t.draw_right(fb, 318.0, y as f32, &format!("{}-{}-{} {:.0}%", c[0] + 1, c[1] + 1, c[2] + 1, cp * 100.0), 12.0, FG);
        }
        t.draw(fb, 20.0, y as f32 + 12.0, &format!("2着 {}  3着 {}", names(&b.second), names(&b.third)), 10.0, DIM);
    }
}

/// 事故の可能性: フライング・落水・転覆・失格などの割合と、その艇が脱落したときの 1着の見込み。
fn draw_risk(fb: &mut Fb, t: &Text, inp: &sim::Input, o: &sim::Output) {
    const DIM: u16 = theme::PALE;
    let r = sim::risk(inp);
    t.draw(fb, 4.0, 30.0, &format!("どれかの事故 {:.1}%  (F {:.1}%  落水・転覆・失格など {:.1}%)", r.any * 100.0, r.any_f * 100.0, r.any_s * 100.0), 11.0, FG);
    let mut idx = [0usize, 1, 2, 3, 4, 5];
    idx.sort_by(|&a, &b| (r.boats[b].f + r.boats[b].s).partial_cmp(&(r.boats[a].f + r.boats[a].s)).unwrap_or(std::cmp::Ordering::Equal));
    for (row, &j) in idx.iter().take(4).enumerate() {
        let y = 45 + row as i32 * 22;
        theme::flag(fb, t, 2, y + 1, j as u32 + 1);
        t.draw(fb, 20.0, y as f32, &format!("F {:.1}%  事故 {:.1}%", r.boats[j].f * 100.0, r.boats[j].s * 100.0), 12.0, FG);
        let w = sim::win_without(o, j);
        let rest = w.iter().map(|(i, p)| format!("{}号艇{:.0}%", i + 1, p * 100.0)).collect::<Vec<_>>().join(" ");
        t.draw(fb, 20.0, y as f32 + 11.0, &format!("{}号艇が抜けたら 1着は {rest}", j + 1), 10.0, DIM);
    }
}

/// 厳選: 確率(補正後)が 12% 以上の買い目を、確率の高い順に最大 SELECT_MAX 点(2 点)と、過去 1 年の回収率で出す。なければ「厳選なし」。
fn draw_picks(fb: &mut Fb, t: &Text, x: f32, y: f32, p: &model::Prediction, perms: &[[usize; 3]], direct: bool) {
    const DIM: u16 = theme::PALE;
    let mut sel: Vec<(usize, f64)> = (0..120).filter(|&i| p.p[i] >= SELECT_TH).map(|i| (i, p.p[i])).collect();
    sel.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    if sel.is_empty() {
        t.draw(fb, x, y, "厳選なし(12%以上の買い目なし)", 11.0, DIM);
        return;
    }
    // 1 行(下の行は、レース名の行と重なる)。入る点数だけ出し、入れば過去 1 年の回収率も添える
    let roi = if direct { SELECT_ROI_DIRECT } else { SELECT_ROI_PRE };
    let avail = fb.w as f32 - x - 4.0;
    let mut text = String::new();
    for n in (1..=sel.len().min(SELECT_MAX)).rev() {
        let list: Vec<String> = sel.iter().take(n).map(|&(i, v)| format!("{} {:.0}%", combo_text(perms, i), v * 100.0)).collect();
        let base = format!("厳選 {}", list.join(" "));
        let with_roi = format!("{base} 回収約{roi}%");
        if t.width(&with_roi, 10.0) <= avail {
            text = with_roi;
            break;
        }
        if t.width(&base, 10.0) <= avail && text.is_empty() {
            text = base;
        }
    }
    t.draw(fb, x, y, &text, 10.0, HI);
}

/// 本線の 6 点を、画面に出す確率(補正後)の高い順に並べる。6 点の顔ぶれは変えない(選ぶのは補正の前の確率。検証と同じ)。
fn line_by_shown_prob(p: &model::Prediction) -> Vec<usize> {
    let mut v = p.line.clone();
    v.sort_by(|&a, &b| p.p[b].partial_cmp(&p.p[a]).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    v
}

/// 厳選の買い目か(確率が 12% 以上で、確率の高い順に SELECT_MAX 番目までの買い目)。
fn is_pick(p: &model::Prediction, i: usize) -> bool {
    if p.p[i] < SELECT_TH {
        return false;
    }
    (0..120).filter(|&j| p.p[j] > p.p[i] || (p.p[j] == p.p[i] && j < i)).count() < SELECT_MAX
}

/// RGB565 の色を 50% の明るさにする。
fn half_bright(c: u16) -> u16 {
    let (r, g, b) = ((c >> 11) & 0x1f, (c >> 5) & 0x3f, c & 0x1f);
    ((r / 2) << 11) | ((g / 2) << 5) | (b / 2)
}

/// 厳選: 買い目の確率(補正後)がこれ以上の買い目。過去 1 年の回収率は、前日の予想で約 86%(全レースの約 25%)、直前版で約 SELECT_ROI_DIRECT%。
const SELECT_TH: f64 = model::PICK_TH;
/// 厳選に出す点数の上限。3 番目以降の買い目は出さない。
const SELECT_MAX: usize = 2;
const SELECT_ROI_PRE: u32 = 86;
const SELECT_ROI_DIRECT: u32 = 87;

/// 展開ボードのゴールの線の位置(画面の左端から)。
const GOAL_X: i32 = 300;

/// 展開ボードの場面の番号: 0 スタート、1 1M、2 2M、3 ゴール、4 もし、5 事故。
const STAGE_IF: usize = 4;
const STAGE_RISK: usize = 5;

/// 展開シミュレータの下の 1 行と、キーの案内。
fn sim_bottom(fb: &mut Fb, t: &Text, sess: &sim::Session, o: &sim::Output, moving: bool, mode: &str) {
    let edit = if sess.edited() { "・入力あり" } else { "" };
    let line = if sess.stage == STAGE_IF {
        if o.dev.is_some() { "展開と2着・3着は直前の予想(過去の結果で確かめた確率)" } else { "可能性の試算です(1M・2Mと同じく、結果では検証できていません)" }.to_string()
    } else if sess.stage == STAGE_RISK {
        "過去の結果の割合。F・出遅れは舟券が返還、落水・転覆・失格ははずれ".to_string()
    } else if matches!(sess.stage, 1 | 2) {
        // 直前版の予想の展開の確率があればそれを(その他 = 抜き・恵まれ)、なければシミュレーションの割合を出す
        // 画面の幅に収めるため、見出しはどちらも「決まり手」(元がどちらかは「もし」の画面の下に書く)
        let kp: [f64; 6] = match o.dev.as_ref() {
            Some(dv) => {
                let k5 = dev::by_kimarite(&dv.p);
                std::array::from_fn(|k| if k < dev::NK { k5[k] } else { 0.0 })
            }
            None => o.kim_p,
        };
        let name = |k: usize| if o.dev.is_some() && k == 4 { "その他" } else { sim::KIM[k] };
        let mut ks: Vec<usize> = (0..6).filter(|&k| kp[k] >= 0.005).collect();
        ks.sort_by(|&a, &b| kp[b].partial_cmp(&kp[a]).unwrap_or(std::cmp::Ordering::Equal));
        let list: Vec<String> = ks.iter().take(3).map(|&k| format!("{}{:.0}%", name(k), kp[k] * 100.0)).collect();
        format!("想定 {mode}{edit}  決まり手 {}", list.join(" "))
    } else {
        let mut idx = [0usize, 1, 2, 3, 4, 5];
        idx.sort_by(|&a, &b| o.win[b].partial_cmp(&o.win[a]).unwrap_or(std::cmp::Ordering::Equal));
        format!("想定 {mode}{edit}  1着 {}号艇{:.0}% {}号艇{:.0}% {}号艇{:.0}%", idx[0] + 1, o.win[idx[0]] * 100.0, idx[1] + 1, o.win[idx[1]] * 100.0, idx[2] + 1, o.win[idx[2]] * 100.0)
    };
    t.draw(fb, 2.0, 135.0, &line, 11.0, FG);
    if let Some(ty) = &sess.typing {
        footer(fb, t, &format!("{}号艇のST {}  0〜9で打つ F=フライング Enter確定(空なら消す) Esc取消", sess.sel + 1, ty.label()));
    } else {
        footer(fb, t, "1-6艇 F↑X↓進入 S ST入力 Tab場面 D直前情報 I再取得 R戻す Esc戻る");
    }
    if moving {
        FOOT_SCROLL.store(true, Ordering::Relaxed); // 舟が動いている間は、細かく描き直す
    }
}

/// 詳細の画面のページの数(本線、ボックス、選手)。
const DETAIL_PAGES: usize = 3;

/// 詳細の画面の選手のページ: 艇ごとの 登録番号・氏名・性別・年齢。
fn draw_racers(fb: &mut Fb, t: &Text, r: &Race, scr: &[usize]) {
    const DIM: u16 = theme::PALE;
    let w = fb.w as i32;
    for (x, s) in [(28.0, "登録番号"), (92.0, "選手名"), (184.0, "性別"), (226.0, "年齢")] {
        t.draw(fb, x, 17.0, s, 11.0, DIM);
    }
    for (j, b) in r.boats.iter().enumerate().take(6) {
        let y = 31 + j as i32 * 15;
        let yf = y as f32 - 2.0;
        theme::entry_row(fb, y - 1, w, 15, j, j % 2 == 0);
        theme::flag(fb, t, 6, y, j as u32 + 1);
        let Some(b) = b else {
            t.draw(fb, 92.0, yf, "番組表に載っていません", 12.0, DIM);
            continue;
        };
        t.draw(fb, 28.0, yf, &b.toban.to_string(), 13.0, FG);
        t.draw(fb, 92.0, yf, if b.full.is_empty() { &b.name } else { &b.full }, 13.0, FG);
        let (sex, c) = match b.female {
            Some(true) => ("女", theme::PINK),
            Some(false) => ("男", FG),
            None => ("-", DIM),
        };
        t.draw(fb, 188.0, yf, sex, 13.0, c);
        t.draw(fb, 226.0, yf, &format!("{:.0}歳", b.age), 13.0, FG);
        if scr.contains(&j) {
            t.draw_right(fb, w as f32 - 4.0, yf, "欠場", 12.0, RED);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_detail(fb: &mut Fb, t: &Text, app: &App, ymd: &str, it: &Item, res: Option<&data::RaceResult>, sod: i64, pr: &Params, perms: &[[usize; 3]], vname: &str, dp: Option<model::Prediction>, page_scr: &[usize], od: Option<&OddsState>) {
    const DIM: u16 = theme::PALE;
    let r = &it.race;
    header(fb, t, app, &format!("{vname} {}R {}", r.rno, r.deadline));
    let mark = app.marks.contains(&race_key(ymd, r));
    if app.day_ofs == 0 {
        let left = deadline_sec(r).unwrap_or(0) - sod;
        t.draw_right(fb, 200.0, 0.0, &fmt_left(left), 13.0, if left < 300 { HI } else { FG });
    }
    let mut scr = app.scratched.get(&race_key(ymd, r)).cloned().unwrap_or_default();
    // 直前情報のページに載っていない艇(欠場)も、欠場として扱う
    for &j in page_scr {
        if !scr.contains(&j) {
            scr.push(j);
        }
    }
    // 展示のあとの直前情報がそろっていれば、直前版の予想(展示タイム、風と波、進入、チルト、整備、風向を足した重み)を出す
    let direct = dp.is_some();
    let pr: &Params = if direct { model::params_direct() } else { pr };
    let adjusted = dp.as_ref().or(it.pred.as_ref()).map(|p| {
        if scr.is_empty() {
            p.clone()
        } else {
            let mut q = model::select(pr, perms, p.p.clone(), &scr);
            q.yellow = p.yellow;
            q
        }
    });
    let Some(p) = &adjusted else {
        t.draw(fb, 8.0, 60.0, "このレースは番組表を読めなかったため予想がありません", 12.0, FG);
        footer(fb, t, "Esc戻る F↑X↓前後");
        return;
    };
    if app.detail_page == 2 {
        draw_racers(fb, t, r, &scr);
    } else {
        // 左: 6 艇
        t.draw(fb, 25.0, 17.0, "級", 11.0, DIM);
        t.draw_right(fb, 74.0, 17.0, "勝率", 11.0, DIM);
        t.draw_right(fb, 112.0, 17.0, "3着内%", 11.0, DIM);
        for j in 0..6 {
            let y = 31 + j as i32 * 15;
            let yf = y as f32 - 1.0;
            let inset = p.four.contains(&j);
            theme::entry_row(fb, y - 1, 117, 15, j, inset);
            theme::flag(fb, t, 6, y, j as u32 + 1);
            if scr.contains(&j) {
                t.draw(fb, 25.0, yf, "欠場", 12.0, RED);
                continue;
            }
            if let Some(b) = &r.boats[j] {
                t.draw(fb, 25.0, yf, &b.grade, 12.0, FG);
                t.draw_right(fb, 74.0, yf, &format!("{:.2}", b.nw), 12.0, FG);
            }
            t.draw_right(fb, 112.0, yf, &format!("{:.0}", p.top3[j] * 100.0), 12.0, if inset { HI } else { FG });
        }
        // 右: 星、本線またはボックス
        let x0 = 124.0;
        let (sc, col) = star_cell(p);
        t.draw(fb, x0, 17.0, &sc, 14.0, col);
        if direct {
            t.draw(fb, x0 + 78.0, 18.0, "直前の予想", 11.0, GUIDE_BLUE);
        }
        if mark {
            t.draw_right(fb, fb.w as f32 - 4.0, 17.0, "通知", 13.0, HI);
        }
        let ss = star_stat(pr, p.star);
        if app.detail_page == 0 {
            let hit = ss.map(|s| format!("本線6点 的中約{:.0}% 回収約{:.0}%", s.line_hit * 100.0, s.line_roi * 100.0)).unwrap_or_default();
            t.draw(fb, x0, 34.0, &hit, 11.0, FG);
            // 厳選があるレースでは、厳選以外の買い目を 50% 暗くして、厳選の買い目を目立たせる
            let has_pick = p.p.iter().any(|&v| v >= SELECT_TH);
            for (k, &i) in line_by_shown_prob(p).iter().enumerate() {
                let x = x0 + (k / 3) as f32 * 98.0;
                let y = 52.0 + (k % 3) as f32 * 17.0;
                let dim_it = has_pick && !is_pick(p, i);
                let (c1, c2) = if dim_it { (half_bright(FG), half_bright(DIM)) } else { (FG, DIM) };
                t.draw(fb, x, y, &combo_text(perms, i), 14.0, c1);
                t.draw(fb, x + 50.0, y + 2.0, &format!("{:.1}%", p.p[i] * 100.0), 11.0, c2);
            }
            draw_picks(fb, t, x0, 108.0, p, perms, direct);
        } else {
            let hit = ss.map(|s| format!("ボックス24点 的中 約{:.0}%", s.box_hit * 100.0)).unwrap_or_default();
            t.draw(fb, x0, 34.0, &hit, 12.0, FG);
            let mut four = p.four.clone();
            four.sort();
            let s: Vec<String> = four.iter().map(|b| (b + 1).to_string()).collect();
            t.draw(fb, x0, 54.0, &format!("{} ボックス", s.join("・")), 16.0, FG);
            let roi = ss.map(|s| format!("過去の回収率 約{:.0}%", s.box_roi * 100.0)).unwrap_or_default();
            t.draw(fb, x0, 80.0, &roi, 11.0, DIM);
            draw_picks(fb, t, x0, 108.0, p, perms, direct);
        }
    }
    theme::pages(fb, 268, 23, app.detail_page, DETAIL_PAGES);
    let note = if let Some(r) = res {
        let (txt, _) = result_mark(perms, Some(p), r);
        let line_ret = model::settle(perms, &p.line, r);
        let box_ret = model::settle(perms, &model::box_combos(perms, &p.four), r);
        format!("結果 {txt}  本線{:.0}円/600円 ボックス{:.0}円/2400円", line_ret * 100.0, box_ret * 100.0)
    } else if scr.is_empty() {
        "1〜6: 欠場の艇を入れて予想し直す".to_string()
    } else {
        "欠場の艇を除いて予想し直しました(★は目安)".to_string()
    };
    t.draw(fb, 2.0, 124.0, &format!("{}  {}", r.name, note), 11.0, DIM);
    if let Some(line) = odds_line(od, p, perms) {
        t.draw(fb, 2.0, 138.0, &line.0, 10.0, line.1);
    }
    footer(fb, t, "Z←C→画面 F↑X↓前後 E展開 I直前情報 Oオッズ S通知 Esc戻る H説明");
}

/// 詳細の画面のオッズの行: 厳選の買い目ごとに「読んだオッズ → 予想した確定のオッズ、EV(確率 × 予想した確定のオッズ)」。
fn odds_line(od: Option<&OddsState>, p: &Prediction, perms: &[[usize; 3]]) -> Option<(String, u16)> {
    const DIM: u16 = theme::PALE;
    let od = od?;
    if od.pending {
        return Some(("オッズを読んでいます".into(), DIM));
    }
    if let Some(e) = &od.err {
        return Some((format!("オッズ: {e}"), DIM));
    }
    let o = od.odds.as_ref()?;
    let picks = model::picks(p);
    if picks.is_empty() {
        return Some((format!("オッズ {} 厳選なし", od.at), DIM));
    }
    let Some(f) = odds::predicted_final(o, &p.p) else {
        return Some((format!("オッズ {} そろっていないため EV を出せません", od.at), DIM));
    };
    let parts: Vec<String> = picks
        .iter()
        .map(|&i| format!("{} {:.1}→{:.1}倍 EV{:.2}", combo_text(perms, i), o[i].unwrap_or(0.0), f[i], p.p[i] * f[i]))
        .collect();
    let good = picks.iter().any(|&i| p.p[i] * f[i] >= 1.0);
    Some((format!("オッズ {} {}", od.at, parts.join("  ")), if good { HI } else { FG }))
}

/// 版・モデル・検証結果の画面のページ数。
const ABOUT_PAGES: usize = 2;

/// 版・モデル・検証結果の情報(`model/about.json`)。版やモデルを替えたら、ここも更新する(試験 `about_info_matches_the_build` が確かめる)。
#[derive(Deserialize)]
struct About {
    /// 版の 3 つは、画面ではなく試験(いまのビルドと合っているか)で使う。
    #[allow(dead_code)]
    app_version: String,
    #[allow(dead_code)]
    pre_version: String,
    #[allow(dead_code)]
    direct_version: String,
    check_period: String,
    check_races: u32,
    line_hit_roi: HashMap<String, [f64; 2]>,
    pick_roi: HashMap<String, u32>,
}

/// 3 桁ごとにカンマを入れる(55935 → 55,935)。
#[allow(unknown_lints, clippy::manual_is_multiple_of)]
fn with_commas(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn about() -> &'static About {
    static A: std::sync::OnceLock<About> = std::sync::OnceLock::new();
    A.get_or_init(|| serde_json::from_str(include_str!("../model/about.json")).expect("about.json"))
}

/// アプリについての 1 ページ目の文(1 度だけ作る)。
fn about_page1() -> &'static Vec<String> {
    static P: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let a = about();
        vec![
            format!("KyoteiMania Ver. {}", env!("CARGO_PKG_VERSION")),
            "前日の予想のモデル".to_string(),
            format!("  {}", model::params().version),
            "直前の予想のモデル".to_string(),
            format!("  {}", model::params_direct().version),
            "検証期間".to_string(),
            format!("  {}({}レース)", a.check_period, with_commas(a.check_races)),
        ]
    })
}

/// 検証結果の表の行: (見出し, [前日の的中, 前日の回収率, 直前の的中, 直前の回収率])。★ごとはモデルのファイルの検証年の表から、全体は about.json から出す。
fn about_rows() -> &'static Vec<(String, [String; 4])> {
    static R: std::sync::OnceLock<Vec<(String, [String; 4])>> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let a = about();
        let (pre, direct) = (model::params(), model::params_direct());
        let cell = |p: &Params, k: &str| -> [String; 2] {
            p.stars.get("check").and_then(|m| m.get(k)).map(|s| [format!("{:.1}", s.line_hit * 100.0), format!("{:.1}", s.line_roi * 100.0)]).unwrap_or_default()
        };
        let mut rows: Vec<(String, [String; 4])> = (1..=5)
            .map(|k| {
                let (p, d) = (cell(&pre, &k.to_string()), cell(direct, &k.to_string()));
                (format!("★{k}"), [p[0].clone(), p[1].clone(), d[0].clone(), d[1].clone()])
            })
            .collect();
        let all = |k: &str| a.line_hit_roi.get(k).map(|v| [format!("{:.1}", v[0]), format!("{:.1}", v[1])]).unwrap_or_default();
        let (p, d) = (all("pre"), all("direct"));
        rows.push(("全体".to_string(), [p[0].clone(), p[1].clone(), d[0].clone(), d[1].clone()]));
        rows
    })
}

fn draw_about(fb: &mut Fb, t: &Text, app: &App) {
    const DIM: u16 = theme::PALE;
    let page = app.about_page.min(ABOUT_PAGES - 1);
    header(fb, t, app, &format!("アプリについて {}/{}", page + 1, ABOUT_PAGES));
    if page == 0 {
        let mut y = 20.0;
        for (i, l) in about_page1().iter().enumerate() {
            // 先頭(アプリの名前と版)は、大きな文字で出す
            if i == 0 {
                t.draw(fb, 6.0, y, l, 19.0, HI);
                y += 27.0;
            } else {
                t.draw(fb, 6.0, y, l, 12.0, if l.starts_with("  ") { HI } else { FG });
                y += 17.0;
            }
        }
    } else {
        // 検証結果の表(本線 6 点の的中と回収率)。数字は、右端をそろえて出す
        let (x_pre_hit, x_pre_roi, x_dir_hit, x_dir_roi) = (112.0_f32, 164.0_f32, 228.0_f32, 284.0_f32);
        let sz = 11.0;
        t.draw(fb, 4.0, 18.0, "本線6点", sz, FG);
        t.draw(fb, 96.0, 18.0, "前日の予想", sz, HI);
        t.draw(fb, 212.0, 18.0, "直前の予想", sz, HI);
        t.draw(fb, 4.0, 31.0, "自信度", sz, DIM);
        for (x, s) in [(x_pre_hit, "的中%"), (x_pre_roi, "回収率%"), (x_dir_hit, "的中%"), (x_dir_roi, "回収率%")] {
            t.draw_right(fb, x, 31.0, s, sz, DIM);
        }
        fb.rect(0, 45, fb.w as i32, 1, DIM);
        fb.rect(68, 18, 1, 106, DIM);
        fb.rect(176, 18, 1, 106, DIM);
        for (i, (name, v)) in about_rows().iter().enumerate() {
            let y = 47.0 + i as f32 * 13.0;
            if name == "全体" {
                fb.rect(0, y as i32 - 1, fb.w as i32, 1, DIM);
            }
            t.draw(fb, 4.0, y, name, sz, FG);
            for (x, s) in [(x_pre_hit, &v[0]), (x_pre_roi, &v[1]), (x_dir_hit, &v[2]), (x_dir_roi, &v[3])] {
                t.draw_right(fb, x, y, s, sz, FG);
            }
        }
        t.draw(fb, 4.0, 127.0, &format!("厳選の回収率 前日 {}%  直前 {}%", about().pick_roi.get("pre").copied().unwrap_or(0), about().pick_roi.get("direct").copied().unwrap_or(0)), sz, FG);
        t.draw(fb, 4.0, 140.0, "どの買い方も、回収率は100%に届きません。", sz, DIM);
    }
    footer(fb, t, "Z←C→ ページ  Esc戻る");
}

fn draw_settings(fb: &mut Fb, t: &Text, app: &App) {
    header(fb, t, app, "設定");
    let cache = CACHE_SD.load(Ordering::SeqCst);
    let wifi = WIFI_RESET.load(Ordering::SeqCst);
    let sleep = SLEEP_SECS.load(Ordering::SeqCst);
    let onoff = |b: bool| if b { "する".to_string() } else { "しない".to_string() };
    let n_ch = app.ncfg.channels().len();
    let notify_val = if n_ch == 0 { "なし".to_string() } else { format!("{n_ch}件") };
    let rows = [("キャッシュをSDに残す", onoff(cache)), ("通信が続けて失敗したらWi-Fiをつなぎ直す", onoff(wifi)), ("画面を暗くするまで", sleep_label(sleep)), ("通知の送り先(Telegram・LINE・Webhook)", notify_val)];
    for (i, (name, val)) in rows.iter().enumerate() {
        let y = 18 + i as i32 * 15;
        if i == app.settings_sel {
            theme::selected(fb, y, 15);
        }
        t.draw(fb, theme::LANE + 2.0, y as f32, name, if i == 1 || i == 3 { 11.0 } else { 13.0 }, FG);
        t.draw_right(fb, fb.w as f32 - 4.0, y as f32, val, 13.0, HI);
    }
    let sleep_text = if sleep == 0 {
        "キーを押さなくても、画面を暗くしません。".to_string()
    } else {
        format!("キーを{sleep}秒押さないと、画面を暗くします。")
    };
    let lines: [&str; 5] = match (app.settings_sel, cache, wifi) {
        (3, _, _) => [
            "締切の通知とマクロの通知を、Telegram・LINE・",
            "Webhookへも送ります。音と表示は今までどおりです。",
            "Enterで、送り先を入れる画面を開きます。",
            "届かなかった通知は、間隔をあけて再送します",
            "(24時間まで)。",
        ],
        (2, _, _) => [
            sleep_text.as_str(),
            "Z←C→ で 15秒・30秒・60秒・90秒・120秒・",
            "しない から選びます(既定は30秒)。",
            "暗い間も、締切の通知は鳴ります。",
            "長くすると、電池の減りが早くなります。",
        ],
        (0, true, _) => [
            "取得したファイルを、圧縮したままSDに残します。",
            "再起動のあとも使います。1週間より前の日は消します。",
            "SDカードは書き込める回数に限りがあり、",
            "この設定は書き込みを増やして寿命を縮めます。",
            "期別成績は、設定にかかわらず期ごとに1回残します。",
        ],
        (0, false, _) => [
            "番組表と選手と場の表は、メモリ上に置き、",
            "再起動すると消えます。SDには書きません。",
            "期別成績だけは、期ごとに1回SDに残します。",
            "「する」にすると、番組表と表も残せますが、",
            "SDカードへの書き込みが増え、寿命を縮めます。",
        ],
        (_, _, true) => [
            "通信に失敗したら、Wi-Fiをつなぎ直します。",
            "切れているときは、すぐにつなぎます。つながって",
            "いるのに通信できないときは、いったん切ります",
            "(10分に1回まで)。その間は、ほかのアプリの",
            "通信も途切れます。",
        ],
        (_, _, false) => [
            "通信の失敗が続いても、Wi-Fiには触りません。",
            "「する」にすると、通信に失敗したとき、",
            "Wi-Fiをつなぎ直します。",
            "つなぎ直している間は、ほかのアプリの通信も",
            "途切れます。",
        ],
    };
    for (i, l) in lines.iter().enumerate() {
        t.draw(fb, 6.0, 82.0 + i as f32 * 14.0, l, 12.0, FG);
    }
    footer(fb, t, "F↑X↓ 選ぶ  Enter Z←C→ 切替  Esc戻る");
}

/// 通知の送り先の画面の項目: (名前, 送り先の名前)。最後の項目は、試験の送信。
const NOTIFY_ROWS: [(&str, &str); 6] = [
    ("Telegram のトークン", "telegram"),
    ("Telegram の chat id", "telegram"),
    ("LINE のトークン", "line"),
    ("LINE の user id", "line"),
    ("Webhook の URL", "webhook"),
    ("試験の通知を送る", ""),
];

fn notify_value(c: &notify::Config, i: usize) -> String {
    match i {
        0 => notify::masked(&c.telegram_token),
        1 => notify::masked(&c.telegram_chat_id),
        2 => notify::masked(&c.line_token),
        3 => notify::masked(&c.line_user_id),
        4 => notify::url_host(&c.webhook_url),
        _ => "Enter".into(),
    }
}

fn notify_field(c: &notify::Config, i: usize) -> &str {
    match i {
        0 => &c.telegram_token,
        1 => &c.telegram_chat_id,
        2 => &c.line_token,
        3 => &c.line_user_id,
        _ => &c.webhook_url,
    }
}

fn set_notify_field(c: &mut notify::Config, i: usize, v: String) {
    match i {
        0 => c.telegram_token = v,
        1 => c.telegram_chat_id = v,
        2 => c.line_token = v,
        3 => c.line_user_id = v,
        _ => c.webhook_url = v,
    }
}

/// 打った文字を足す(大文字のとき、英字は大文字に)。入力の上限まで。
fn text_in_push(ti: &mut TextIn, c: char) {
    if ti.text.chars().count() < TEXT_IN_MAX {
        ti.text.push(if ti.caps { c.to_ascii_uppercase() } else { c });
    }
}

fn draw_notify(fb: &mut Fb, t: &Text, app: &App) {
    const DIM: u16 = theme::PALE;
    header(fb, t, app, "通知の送り先");
    for (i, (name, _)) in NOTIFY_ROWS.iter().enumerate() {
        let y = 18 + i as i32 * 15;
        if i == app.notify_sel {
            theme::selected(fb, y, 15);
        }
        t.draw(fb, theme::LANE + 2.0, y as f32, name, 13.0, FG);
        t.draw_right(fb, fb.w as f32 - 4.0, y as f32, &notify_value(&app.ncfg, i), 13.0, HI);
    }
    let name = NOTIFY_ROWS[app.notify_sel.min(5)].1;
    let on: Vec<&str> = app.ncfg.channels().iter().map(|c| notify::label(c.name())).collect();
    let used = if on.is_empty() { "使う送り先: なし(トークンと宛先の両方を入れると使います)".to_string() } else { format!("使う送り先: {}", on.join("・")) };
    t.draw(fb, 6.0, 112.0, &used, 11.5, FG);
    if let Some(n) = &app.notifier {
        if !name.is_empty() {
            t.draw(fb, 6.0, 126.0, &format!("{}: {}", notify::label(name), n.last_line(name)), 11.5, DIM);
        } else {
            t.draw(fb, 6.0, 126.0, "使う送り先すべてへ、試験の通知を送ります。", 11.5, DIM);
        }
    }
    if let Some(ti) = &app.text_in {
        let (y, size) = (fb.h as i32 - 40, 13.0_f32);
        fb.rect(0, y - 2, fb.w as i32, 42, BG);
        fb.rect(0, y - 2, fb.w as i32, 1, DIM);
        let badge = if ti.caps { "A" } else { "a" };
        t.draw(fb, 4.0, y as f32, &format!("{}[{badge}] 記号[{}]  {}字", NOTIFY_ROWS[ti.field].0, SYMBOLS[ti.sym], ti.text.chars().count()), 11.0, HI);
        // 長いときは、末尾(いま打っている所)を見せる
        let avail = fb.w as f32 - 18.0;
        let mut shown: Vec<char> = ti.text.chars().collect();
        while shown.len() > 1 && t.width(&shown.iter().collect::<String>(), size) > avail {
            shown.remove(0);
        }
        let s: String = shown.iter().collect();
        let lead = if s.chars().count() < ti.text.chars().count() { "…" } else { "" };
        t.draw(fb, 4.0, (y + 14) as f32, &format!("{lead}{s}_"), size, FG);
        footer_hint(fb, t, "Tab 大文字 ↑↓ 記号 Space 記号を入れる Enter 決める Esc やめる");
    } else {
        footer(fb, t, "F↑X↓ 選ぶ  Enter 入力・送信  Esc戻る");
    }
}

/// 入力の欄の下に出す小さな操作の案内。
fn footer_hint(fb: &mut Fb, t: &Text, s: &str) {
    t.draw(fb, 2.0, fb.h as f32 - 12.0, s, 10.0, FOOT);
}

/// マクロに当てはまるレースの行の地の色。
const MAC_BG: u16 = rgb(16, 56, 34);

const ACTION_NAMES: [&str; 5] = ["当てはまるレースの一覧(Tab)", "当てはまるレースの締切5分前・3分前に通知", "一覧で印を付ける", "成績を集計してSDに残す", "直前情報を自動で取り、当てはまったら通知"];

fn action_value(a: &macros::Actions, i: usize) -> bool {
    [a.list, a.notify, a.mark, a.tally, a.notify_late][i]
}

fn toggle_action(a: &mut macros::Actions, i: usize) {
    match i {
        0 => a.list = !a.list,
        1 => a.notify = !a.notify,
        2 => a.mark = !a.mark,
        3 => a.tally = !a.tally,
        _ => a.notify_late = !a.notify_late,
    }
}

/// サンプルは条件を直せないが、通知などの設定は変えられる。変えたらそのサンプルのファイルへすぐ残す。
fn save_sample_actions(app: &mut App) {
    if let Some(stem) = app.mac_stem.clone().filter(|s| macros::is_sample(s)) {
        if let Err(e) = macros::save_as(&app.mac, &stem) {
            app.banner = Some((format!("保存できません: {e}"), Instant::now()));
        }
    }
}

fn draw_macro(fb: &mut Fb, t: &Text, app: &mut App, store: &Store, perms: &[[usize; 3]], ymd: &str) {
    const DIM: u16 = theme::PALE;
    match app.screen {
        Screen::MacroLoad => {
            header(fb, t, app, "マクロを読み込む(SD)");
            if app.load_names.is_empty() {
                t.draw(fb, 8.0, 40.0, "SDに保存したマクロはありません", 13.0, FG);
            }
            let top = app.load_sel.saturating_sub(7);
            for (i, (stem, n)) in app.load_names.iter().enumerate().skip(top).take(8) {
                let y = 18 + (i - top) as i32 * 17;
                if i == app.load_sel {
                    theme::selected(fb, y, 17);
                }
                t.draw(fb, theme::LANE + 2.0, y as f32, n, 13.0, FG);
                if macros::is_sample(stem) {
                    let w = t.width("サンプル", 11.0);
                    t.draw(fb, fb.w as f32 - w - 6.0, y as f32 + 2.0, "サンプル", 11.0, DIM);
                }
            }
            match &app.del_armed {
                Some(_) => footer(fb, t, "もう一度 D で消します(元に戻せません)  ほかのキーでやめる"),
                None => footer(fb, t, "F↑X↓ 選ぶ  Enter 読み込んで編集  C コピー  D 消す  Esc 戻る"),
            }
            return;
        }
        Screen::MacroShare => {
            let code = macros::share_code(&app.mac);
            header(fb, t, app, "マクロを共有");
            // ファイルで渡す方法(端末どうし)と、共有コード(文字列で渡すとき)
            let fname = app.mac_stem.clone().or_else(|| macros::file_stem(&app.mac.name)).map(|s| format!("{s}.json")).unwrap_or_else(|| "(先に W で保存してください)".into());
            let mut lines: Vec<(String, u16)> = vec![
                ("ファイルで渡す".into(), HI),
                (format!("ファイル: {fname}"), FG),
                ("置き場所(SD): ~/.local/share/kyoteimania/macros/".into(), FG),
                ("受け取った人は同じ場所に置くと、L の一覧に出ます".into(), DIM),
                ("共有コードで渡す(受け取った人は I で打ち込む)".into(), HI),
            ];
            let groups: Vec<&str> = code.split('-').collect();
            for line in groups.chunks(6) {
                lines.push((line.join("-"), FG));
            }
            for (i, (l, c)) in lines.iter().enumerate() {
                t.draw(fb, 6.0, 20.0 + i as f32 * 15.0, l, 12.0, *c);
            }
            footer(fb, t, "Esc 戻る");
            return;
        }
        _ => {}
    }
    let name = if app.mac.name.is_empty() { "(名前なし)".to_string() } else { app.mac.name.clone() };
    let title = format!("マクロ {name}{}", if app.mac_on { " 使用中" } else { "" });
    header(fb, t, app, &title);
    let n = macro_rows(app);
    app.mac_sel = app.mac_sel.min(n.saturating_sub(1));
    let rows = 5usize;
    if app.mac_sel < app.mac_scroll {
        app.mac_scroll = app.mac_sel;
    }
    if app.mac_sel >= app.mac_scroll + rows {
        app.mac_scroll = app.mac_sel + 1 - rows;
    }
    let nc = app.mac.conds.len();
    for i in app.mac_scroll..(app.mac_scroll + rows).min(n) {
        let y = 18 + (i - app.mac_scroll) as i32 * 17;
        let sel = i == app.mac_sel;
        if sel {
            theme::selected(fb, y, 17);
        }
        let yf = y as f32;
        if i < nc {
            let c = &app.mac.conds[i];
            // 並びは 項目・値・比べ方(「★の数 3 以上」)。選んでいる所(0 項目、1 比べ方、2 値)を黄色に
            let op = if sel && app.mac_part == 1 { c.op.name() } else { c.op.text() };
            let parts = [(macros::field_name(c.field), 0u8), (c.value_text(), 2), (op.to_string(), 1)];
            let mut x = theme::LANE + 2.0;
            let (join, col) = match (i, c.or) {
                (0, _) => ("IF", DIM),
                (_, false) => ("AND", DIM),
                (_, true) => ("OR", HI),
            };
            t.draw(fb, x, yf, join, 12.0, col);
            x += 34.0;
            if c.open > 0 {
                let o = "(".repeat(c.open as usize);
                t.draw(fb, x, yf, &o, 13.0, HI);
                x += t.width(&o, 13.0) + 2.0;
            }
            for (p, k) in parts.iter() {
                if p.is_empty() {
                    continue;
                }
                let col = if sel && app.mac_part == *k { HI } else { FG };
                t.draw(fb, x, yf, p, 13.0, col);
                x += t.width(p, 13.0) + 6.0;
            }
            if c.close > 0 {
                t.draw(fb, x - 4.0, yf, &")".repeat(c.close as usize), 13.0, HI);
            }
        } else {
            let a = i - nc;
            t.draw(fb, theme::LANE + 2.0, yf, ACTION_NAMES[a], 12.0, FG);
            t.draw_right(fb, fb.w as f32 - 4.0, yf, if action_value(&app.mac.actions, a) { "する" } else { "しない" }, 13.0, HI);
        }
    }
    // 成績: 表示中の日(結果があれば)と、SD の記録の累計
    let mut lines: Vec<String> = vec![];
    if !macros::parens_ok(&app.mac.conds) {
        lines.push("かっこが合っていません(何にも当てはまりません)".into());
    }
    if let Some(day) = store.days.get(ymd) {
        let its: Vec<&Item> = day.items.iter().filter(|it| mac_match(&app.mac, it, perms)).collect();
        let r = macro_day_result(app, day, perms);
        if r.races > 0 {
            lines.push(format!("この日 {}R中{}R 本線 的中{}/{} 回収{:.0}% ボックス回収{:.0}%", day.items.len(), its.len(), r.line_hits, r.races, r.line_roi(), r.box_roi()));
            // 予想(目安)と、実際の的中率: 補正した確率が合っているかを、条件ごとに見られる
            lines.push(format!("本線の的中率 {:.0}%(目安 {:.0}%)  ボックスの的中率 {:.0}%", r.line_hits as f64 / r.races as f64 * 100.0, r.p_sum / r.races as f64 * 100.0, r.box_hits as f64 / r.races as f64 * 100.0));
            if r.pick_tickets > 0 {
                lines.push(format!("厳選 的中{}/{} 回収{:.0}%", r.pick_hits, r.pick_races, r.pick_roi()));
            }
        } else {
            lines.push(format!("この日 当てはまるレース {}R / {}R", its.len(), day.items.len()));
        }
    }
    if let Some(stem) = &app.mac_stem {
        let mut sum = macros::DayResult::default();
        let h = macros::history(stem);
        for r in h.values() {
            sum.add(r);
        }
        if sum.races > 0 {
            let pick = if sum.pick_tickets > 0 { format!(" 厳選 的中{}/{} 回収{:.0}%", sum.pick_hits, sum.pick_races, sum.pick_roi()) } else { String::new() };
            lines.push(format!("記録 {}日 {}R 本線 的中{} 回収{:.0}% ボックス回収{:.0}%{pick}", h.len(), sum.races, sum.line_hits, sum.line_roi(), sum.box_roi()));
        }
    }
    if lines.len() < 3 {
        lines.push("過去に高く見えても偶然のことが多く、今後も同じとは限りません。".into());
    }
    for (i, l) in lines.iter().enumerate() {
        let col = if l.starts_with("かっこ") { HI } else if l.starts_with("過去") { DIM } else { FG };
        t.draw(fb, 4.0, 105.0 + i as f32 * 13.0, l, 10.5, col);
    }
    if let Some(ni) = &app.name_in {
        draw_name_input(fb, t, ni);
        return;
    }
    match &app.input {
        Some((Input::Code, s)) => footer(fb, t, &format!("共有コード: {s}_  Enter 読む  Esc やめる")),
        None if app.mac_stem.as_deref().is_some_and(macros::is_sample) => {
            footer(fb, t, "サンプル 条件は L→C でコピーして直す  Enter 通知等の切替")
        }
        None => footer(fb, t, "Enter 切替 ZC 変更 A足す D消す W保存 L読込 E新規 G使う H 他"),
    }
}

/// 名前の入力の欄(画面の下)。確定した文字・打っているかな(下線)・変換中の文節(今の文節は色を変える)。
fn draw_name_input(fb: &mut Fb, t: &Text, ni: &name_input::NameInput) {
    const DIM: u16 = theme::PALE;
    let (y, size) = (fb.h as i32 - 40, 13.0_f32);
    fb.rect(0, y - 2, fb.w as i32, 40, BG);
    fb.rect(0, y - 2, fb.w as i32, 1, DIM);
    let badge = if ni.kana_on { "あ" } else { "A" };
    let mut x = 4.0;
    t.draw(fb, x, y as f32, &format!("名前[{badge}]"), size, HI);
    x += t.width(&format!("名前[{badge}]"), size) + 6.0;
    let (before, after) = ni.before_after();
    t.draw(fb, x, y as f32, &before, size, FG);
    x += t.width(&before, size);
    let (kana, segs, cur) = ni.preedit();
    if !kana.is_empty() {
        let w = t.width(&kana, size);
        t.draw(fb, x, y as f32, &kana, size, FG);
        fb.rect(x as i32, y + size as i32 + 2, w as i32, 1, FG);
        x += w;
    }
    for (i, s) in segs.iter().enumerate() {
        let w = t.width(s, size);
        if i == cur {
            fb.rect(x as i32, y - 1, w as i32 + 1, size as i32 + 4, SEL);
        }
        t.draw(fb, x, y as f32, s, size, FG);
        fb.rect(x as i32, y + size as i32 + 2, (w as i32 - 1).max(1), 1, FG);
        x += w + 1.0;
    }
    if segs.is_empty() {
        t.draw(fb, x, y as f32, "_", size, FG);
        x += t.width("_", size);
    }
    // カーソルより後ろの文字
    t.draw(fb, x, y as f32, &after, size, FG);
    let hint = match ni.candidate() {
        Some((i, n)) => format!("候補 {i}/{n}  Space次 ↑前 ←→文節 ZC文節の長さ Enter確定 Esc戻す"),
        None => "Ctrl+J/Tab あ/A  ←→ 動く  Space 変換  Enter 決定・保存  Esc やめる".into(),
    };
    footer(fb, t, &hint);
}

/// 説明の画面のページ数(draw_help の pages と同じ数にする)。
const HELP_PAGES: usize = 12;

fn draw_help(fb: &mut Fb, t: &Text, app: &App, pr: &Params) {
    header(fb, t, app, "説明");
    let pages: Vec<Vec<String>> = vec![
        vec![
            "3連単を、前日と直前の2つの予想で出します。".into(),
            "前日: 番組表・期別成績・前日までの成績".into(),
            "直前: 展示タイム・風と向き・波・進入・".into(),
            "チルト・整備を足す(Iで取得)。オッズ不使用".into(),
            "4艇: 3着以内に入る確率の高い4艇".into(),
            "本線: 確率の高い3連単6点(4艇の外も入る)".into(),
            "★: 厳選の回収率の見込み。厳選なしは★1".into(),
            "場の一覧の★×N: その場の★5のレースの数".into(),
        ],
        {
            let mut v = vec![format!("過去の成績(学習 {})", pr.train), "★  本線的中 回収率 ボックス的中 回収率".into()];
            for s in 1..=5u8 {
                if let Some(x) = star_stat(pr, s) {
                    v.push(format!("{}  {:>4.0}%  {:>4.0}%   {:>4.0}%  {:>4.0}%", s, x.line_hit * 100.0, x.line_roi * 100.0, x.box_hit * 100.0, x.box_roi * 100.0));
                }
            }
            v
        },
        vec![
            "投票の機能はありません。購入は20歳以上。".into(),
            "どの買い方も回収率は100%に届きません。".into(),
            "続けて買うと、平均では損をします。".into(),
            "予想は参考です。無理のない範囲で。".into(),
            "のめり込みの相談は、公的な相談窓口へ。".into(),
            "中止・欠場は公式の発表をご覧ください。".into(),
            "欠場の艇を含む買い目と中止のレースは返還。".into(),
        ],
        vec![
            "黄色の★の見方".into(),
            "★の得点(厳選の回収率の見込み)が、全レースの".into(),
            "上位5%で黄色の★1つ、4%で2つ、3%で3つ、".into(),
            "2%で4つ、1%で5つです。厳選なしは付きません。".into(),
            "前日と直前の予想は、それぞれの得点で同じ割合。".into(),
            "安定板のレースは、黄色にせず灰色の★です。".into(),
            "一覧で黄色の★が出るレースは、マクロの「★の数」".into(),
            "の条件を満たしません。黄色の★の数で選びます。".into(),
            "100%を超えるとは言えず、検証中です。".into(),
        ],
        vec![
            "通知の送り先".into(),
            "設定(P)の「通知の送り先」で、Telegram・LINE・".into(),
            "Webhookの送り先を入れます。".into(),
            "締切の5分前と3分前の通知と、直前情報のマクロ".into(),
            "一致の通知を、音と表示のほかに、ここへも送ります。".into(),
            "届かなかった通知は、24時間まで間隔をあけて再送し、".into(),
            "送れなかった分は、回復したときに1通で知らせます。".into(),
            "トークンは、設定のファイル(権限0600)に置きます。".into(),
        ],
        vec![
            "キー操作".into(),
            "F↑ X↓: 選ぶ  Enter: 開く  Esc: 戻る".into(),
            "Z← C→: 一覧で日付、詳細で本線/ボックス/選手".into(),
            "Tab: 場→これから→時間順→黄色の★のみ".into(),
            "T: 今日  A: 明日  詳細の F↑ X↓: 前後のレース".into(),
            "S: 締切の5分前と3分前に、音と表示で知らせる".into(),
            "1〜6: 欠場の艇を入れて、予想し直す".into(),
            "M: 音 V: 音量 R: 再取得 P: 設定 Y: ゲーム".into(),
        ],
        vec![
            "展開ボード(詳細で E。I は直前情報→展開へ)".into(),
            "予想のモデルとは別の式で、スタート→1M→2M→".into(),
            "ゴールの並びを出します。進入(F↑X↓)や ST(S)を".into(),
            "入力すると出し直し、なければ平均STから引きます。".into(),
            "D: 直前情報(展示タイム・チルト・風・波)を反映。".into(),
            "「もし」「事故」は可能性の試算。1M・2Mは推定です。".into(),
            "直前情報がそろい入力を変えていなければ、決まり手".into(),
            "と「もし」は直前の予想の確率を使います。".into(),
        ],
        vec![
            "直前の予想と厳選".into(),
            "I で展示タイムなどの直前情報がそろうと、".into(),
            "詳細の画面が「直前の予想」になります。".into(),
            "過去1年の本線: 前日 的中38.7%・回収79%、".into(),
            "直前 的中39.5%・回収80%(ともに100%未満)。".into(),
            "詳細の画面の「厳選」は、確率12%以上の買い目。".into(),
            "過去1年の回収率は、前日の予想で約86%、".into(),
            "直前の予想で約87%。ただし100%未満です。".into(),
        ],
        vec![
            "オッズとEV(詳細の画面で O)".into(),
            "3連単のオッズを1回読みます(保存しません)。".into(),
            "締切までの動きを見込んだ確定のオッズの予想と、".into(),
            "EV(確率×予想した確定のオッズ)を厳選に出します。".into(),
            "EVが1以上の買い目があると、行が黄色になります。".into(),
            "マクロの「直前の厳選のEV」は、締切1〜4分前に自動で読みます。".into(),
            "動きの見込みは過去の写しから作った目安で、".into(),
            "EVで選んだ回収率は、まだ確かめていません。".into(),
        ],
        vec![
            "マクロ(G): 条件でレースを絞り込みます".into(),
            "Enter: 項目→値→比べ方  Z C: 変える".into(),
            "A: 足す D: 消す O: AND/OR 9: ( 0: ) G: 使う".into(),
            "N: 名前(Ctrl+J かな/英数 ←→ 動く Space 変換)".into(),
            "W: 保存(上書き。名前を決めても保存) E: 新規".into(),
            "L: 読込・コピー・消す K: 共有 I: コード".into(),
            "動き: 一覧・締切の通知・印・成績の集計".into(),
            format!("Lの一覧に例が{}(条件は直せません)", macros::samples().len()),
        ],
        vec![
            "マクロの項目(当たりやすさの目安)".into(),
            "軸: 4艇で1着の確率が最大の艇".into(),
            "上位3艇: 詳細の画面の3着内%の大きい3艇".into(),
            "4位と5位の差: 大きいほど4艇に絞れる".into(),
            "5・6位の平均: 片方が大きくても平均で見る".into(),
            "x位の3着内率: 5位が24以下なら6位も24以下".into(),
            "軸1着流し: 軸1着、2・3着は残り3艇".into(),
            "回収率が上がる条件ではありません。".into(),
        ],
        vec![
            "マクロの直前情報の項目(取ったレースだけ)".into(),
            "展示タイム・順位、風速、波高、安定板、".into(),
            "進入、直前の予想の★・黄色の★の数・確率・3着内率".into(),
            "取っていないレースは、条件を満たしません。".into(),
            "動き「直前情報を自動で取り、当てはまったら".into(),
            "通知」: 締切15分前から75秒おきに最大8回、".into(),
            "条件に合うかもしれないレースだけ取ります".into(),
            "(1時間に18回まで)。当てはまれば通知。".into(),
        ],
    ];
    debug_assert_eq!(pages.len(), HELP_PAGES);
    let page = &pages[app.help_page.min(pages.len() - 1)];
    for (i, l) in page.iter().enumerate() {
        t.draw(fb, 6.0, 20.0 + i as f32 * 17.0, l, 13.0, if i == 0 { HI } else { FG });
    }
    footer(fb, t, &format!("Z←C→ ページ {}/{}  Esc戻る", app.help_page + 1, pages.len()));
}

/// 同じ種類の画面(知らせを出したままにしてよい範囲): 一覧の 3 画面、マクロの 3 画面、設定と通知の送り先。
fn screen_group(s: Screen) -> u8 {
    match s {
        Screen::Venues | Screen::Races | Screen::Detail => 0,
        Screen::Macro | Screen::MacroLoad | Screen::MacroShare => 1,
        Screen::Settings | Screen::Notify => 2,
        Screen::Help => 3,
        Screen::About => 4,
        Screen::Before | Screen::Sim => 5,
        Screen::GameMenu | Screen::Game | Screen::Quiz => 6,
    }
}

/// キー操作で出た知らせ(「SDに保存しました」など)は、その種類の画面にいる間だけ出す。Esc で別の種類の画面に出たら消す。
/// 締切の通知のように、操作で出たのでない知らせは、どの画面でも出す。
fn settle_banner(app: &mut App, round_screen: Screen, had_keys: bool) {
    let now = app.banner.as_ref().map(|b| b.1);
    if now != app.banner_seen {
        app.banner_origin = if had_keys && now.is_some() { Some(round_screen) } else { None };
        app.banner_seen = now;
    }
    if let Some(o) = app.banner_origin {
        if screen_group(o) != screen_group(app.screen) {
            app.banner = None;
            app.banner_origin = None;
            app.banner_seen = None;
        }
    }
}

/// 説明(H)か設定(P)を開くとき、いまの画面を、Esc で戻る先として覚える(説明・設定・アプリについてから開くときは、そのまま)。
/// マクロの画面の「戻る先」(一覧)は、ここでは書き換えない。書き換えると、マクロの画面で Esc を押しても同じ画面のままになる。
fn remember_overlay_origin(app: &mut App, from: Screen) {
    if !matches!(from, Screen::Help | Screen::Settings | Screen::About) {
        app.overlay_back = from;
    }
}

/// 組んでいるマクロを SD に保存する(W と、名前を決めたとき)。
/// 読み込んだマクロ(サンプル以外)は同じファイルに上書き。新しいマクロとサンプルを直したものは、名前から新しいファイルにする。
fn save_macro(app: &mut App) {
    let own = app.mac_stem.clone().filter(|s| !macros::is_sample(s));
    let target = own.clone().or_else(|| macros::file_stem(&app.mac.name));
    if app.mac.name.trim().is_empty() || target.is_none() {
        app.name_in = Some(name_input::NameInput::new(""));
        app.banner = Some(("名前を付けてから保存します".into(), Instant::now()));
    } else if own.is_none() && target.as_deref().is_some_and(macros::is_sample) {
        app.name_in = Some(name_input::NameInput::new(&app.mac.name));
        app.banner = Some(("サンプルは書き換えません。別の名前を付けて保存します".into(), Instant::now()));
    } else if own.is_none() && target.as_deref().is_some_and(macros::exists) {
        app.name_in = Some(name_input::NameInput::new(&app.mac.name));
        app.banner = Some(("同じ名前のマクロがあります。別の名前を付けてください".into(), Instant::now()));
    } else {
        let stem = target.unwrap_or_default();
        match macros::save_as(&app.mac, &stem) {
            Ok(_) => {
                let stem = Some(stem);
                app.mac_stem = stem.clone();
                if app.mac_on {
                    save_active_macro(stem.as_deref());
                }
                app.banner = Some((format!("SDに保存しました: {}", app.mac.name), Instant::now()));
            }
            Err(e) => app.banner = Some((format!("保存できません: {e}"), Instant::now())),
        }
    }
}

/// マクロの画面を開いている間は、マクロを直している途中。途中の条件(値を回している間など)で通知を出さない。
/// 通知は、画面を出てから、直したあとの条件で出す。
fn editing_macro(app: &App) -> bool {
    matches!(app.screen, Screen::Macro | Screen::MacroLoad | Screen::MacroShare)
}

fn check_alerts(app: &mut App, store: &Store, perms: &[[usize; 3]]) {
    let (today, sod) = jst_now();
    let Some(day) = store.days.get(&today) else { return };
    for it in &day.items {
        let key = race_key(&today, &it.race);
        // 手で付けた通知と、マクロの動き「締切5分前・3分前に通知」に当てはまるレース
        let by_macro = app.mac_on && app.mac.actions.notify && !editing_macro(app) && mac_match(&app.mac, it, perms);
        if !app.marks.contains(&key) && !by_macro {
            continue;
        }
        let Some(d) = deadline_sec(&it.race) else { continue };
        let left = d - sod;
        let stage = if (241..=300).contains(&left) {
            5
        } else if (121..=180).contains(&left) {
            3
        } else {
            continue;
        };
        if !app.alerted.insert((key, stage)) {
            continue;
        }
        let vname = data::VENUES[(it.race.venue as usize).saturating_sub(1).min(23)];
        let four = it.pred.as_ref().map(|p| p.four.iter().map(|b| (b + 1).to_string()).collect::<Vec<_>>().join("")).unwrap_or_default();
        app.banner = Some((format!("{stage}分前 {vname} {}R  4艇 {four}", it.race.rno), Instant::now()));
        if let Some(n) = app.notifier.as_ref() {
            n.send(&format!("【KyoteiMania】{stage}分前 {vname} {}R", it.race.rno), &alert_body(it, it.pred.as_ref(), perms, None, false));
        }
        if !app.muted {
            play(stage, VOLUMES[app.vol]);
        }
    }
}

/// 通知(Telegram・LINE・Webhook)の本文: 締切の時刻、★、4 艇、本線の 6 点。`mac` は、当てはまったマクロの名前。
fn alert_body(it: &Item, p: Option<&Prediction>, perms: &[[usize; 3]], mac: Option<&str>, direct: bool) -> String {
    let mut lines = vec![format!("締切 {}", it.race.deadline)];
    if let Some(m) = mac {
        lines.push(format!("マクロ「{m}」に当てはまりました"));
    }
    if let Some(p) = p {
        lines.push(if p.yellow > 0 { format!("黄色の★{}", p.yellow) } else { format!("★{}", p.star) });
        lines.push(format!("4艇 {}", p.four.iter().map(|b| (b + 1).to_string()).collect::<Vec<_>>().join("")));
        lines.push(format!("本線 {}", p.line.iter().map(|&i| combo_text(perms, i)).collect::<Vec<_>>().join(" ")));
        // 厳選: 確率(補正後)が 12% 以上の買い目を、確率の高い順に最大 2 点(画面と同じ)。過去 1 年の回収率も添える
        let picks = model::picks(p);
        lines.push(if picks.is_empty() {
            "厳選なし(12%以上の買い目なし)".to_string()
        } else {
            let list: Vec<String> = picks.iter().map(|&i| format!("{} {:.0}%", combo_text(perms, i), p.p[i] * 100.0)).collect();
            format!("厳選 {}(過去1年の回収率 約{}%)", list.join(" "), if direct { SELECT_ROI_DIRECT } else { SELECT_ROI_PRE })
        });
    } else {
        lines.push("予想なし".into());
    }
    lines.join("\n")
}

/// 通信が切れていて、サイトに届かなかった直前情報の取得(レースのキー)。
static UNREACHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 直前情報を使うマクロ(「直前情報を自動で取り、当てはまったら通知」がする)のとき、締切の近いレースの直前情報を自動で取りに行く。
/// 取りに行くのは、直前情報の条件を「満たすかもしれない」として数えて当てはまり、まだ展示タイムがそろっていないレースだけ。
/// 締切の 15 分前から 1 分前まで、75 秒あけて最大 8 回。自動の取得は 1 時間に 18 回までで、残りは手で取る分に残す。
fn auto_before(app: &mut App, store: &Store, perms: &[[usize; 3]]) {
    if !(app.mac_on && app.mac.actions.notify_late) || !app.mac.uses_late() {
        return;
    }
    if BEFORE_REQ.lock().map(|g| g.is_some()).unwrap_or(true) || store.before.values().any(|b| b.pending) {
        return;
    }
    let now = Instant::now();
    // サイトに届かなかった分は、回数に数えない(間隔はそのまま)
    for key in UNREACHED.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default() {
        if let Some((n, _)) = app.auto_try.get_mut(&key).filter(|(n, _)| *n > 0) {
            *n -= 1;
            app.auto_hour.pop_back();
        }
    }
    while app.auto_hour.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(3600)) {
        app.auto_hour.pop_front();
    }
    if app.auto_hour.len() >= 18 || app.auto_hour.back().is_some_and(|t| now.duration_since(*t) < Duration::from_secs(6)) {
        return;
    }
    let (today, sod) = jst_now();
    let Some(day) = store.days.get(&today) else { return };
    let mut best: Option<(i64, u32, u32, String)> = None;
    for it in &day.items {
        let Some(d) = deadline_sec(&it.race) else { continue };
        let left = d - sod;
        if !(60..=900).contains(&left) {
            continue;
        }
        if it.late.as_ref().is_some_and(|l| l.done) {
            continue; // 展示タイムはそろっている
        }
        let key = race_key(&today, &it.race);
        if let Some((n, last)) = app.auto_try.get(&key) {
            if *n >= 8 || now.duration_since(*last) < Duration::from_secs(75) {
                continue;
            }
        }
        let v = macros::RaceView { race: &it.race, pred: it.pred.as_ref(), grade: &it.grade, perms, late: it.late.as_ref() };
        if !v.may_match(&app.mac) {
            continue;
        }
        if best.as_ref().map(|b| left < b.0).unwrap_or(true) {
            best = Some((left, it.race.venue, it.race.rno, key));
        }
    }
    if let Some((_, venue, rno, key)) = best {
        if let Ok(mut g) = BEFORE_REQ.lock() {
            *g = Some((today, venue, rno));
            let e = app.auto_try.entry(key).or_insert((0, now));
            e.0 += 1;
            e.1 = now;
            app.auto_hour.push_back(now);
        }
    }
}

/// マクロが直前の EV を使い、直前情報を自動で取る設定のとき、展示のあとの直前の予想があるレースのうち、
/// ほかの条件に当てはまりうるものの 3 連単オッズを、締切の 1〜4 分前に 1 回だけ自動で読む(失敗したら 1 回だけ読み直す)。
fn auto_odds(app: &mut App, store: &Store) {
    if !(app.mac_on && app.mac.actions.notify_late) || !app.mac.conds.iter().any(|c| c.field == macros::Field::DEv) {
        return;
    }
    if ODDS_REQ.lock().map(|g| g.is_some()).unwrap_or(true) || store.odds.values().any(|o| o.pending) {
        return;
    }
    let (today, sod) = jst_now();
    let Some(day) = store.days.get(&today) else { return };
    let perms = model::perms();
    let mut best: Option<(i64, u32, u32)> = None;
    for it in &day.items {
        let Some(d) = deadline_sec(&it.race) else { continue };
        let left = d - sod;
        if !(60..=240).contains(&left) || it.late.as_ref().and_then(|l| l.pred.as_ref()).is_none() {
            continue;
        }
        let key = race_key(&today, &it.race);
        let tries = app.odds_try.get(&key).copied().unwrap_or(0);
        if store.odds.get(&key).is_some_and(|o| o.odds.is_some()) || tries >= 2 {
            continue;
        }
        let v = macros::RaceView { race: &it.race, pred: it.pred.as_ref(), grade: &it.grade, perms: &perms, late: it.late.as_ref() };
        if !v.may_match(&app.mac) {
            continue;
        }
        if best.map(|b| left < b.0).unwrap_or(true) {
            best = Some((left, it.race.venue, it.race.rno));
        }
    }
    if let Some((_, venue, rno)) = best {
        *app.odds_try.entry(format!("{today}-{venue}-{rno}")).or_insert(0) += 1;
        if let Ok(mut g) = ODDS_REQ.lock() {
            *g = Some((today, venue, rno));
        }
    }
}

/// 直前情報を取ったレースが、マクロの条件に当てはまったら、通知する(締切の前だけ。1 レースに 1 回)。
fn check_late_alerts(app: &mut App, store: &Store, perms: &[[usize; 3]]) {
    if !(app.mac_on && app.mac.actions.notify_late) || !app.mac.uses_late() || editing_macro(app) {
        return;
    }
    let (today, sod) = jst_now();
    let Some(day) = store.days.get(&today) else { return };
    for it in &day.items {
        if it.late.is_none() || !mac_match(&app.mac, it, perms) {
            continue;
        }
        let Some(d) = deadline_sec(&it.race) else { continue };
        if d - sod <= 0 {
            continue;
        }
        if !app.alerted.insert((race_key(&today, &it.race), 9)) {
            continue;
        }
        let vname = data::VENUES[(it.race.venue as usize).saturating_sub(1).min(23)];
        let p = it.late.as_ref().and_then(|l| l.pred.as_ref()).or(it.pred.as_ref());
        let four = p.map(|p| p.four.iter().map(|b| (b + 1).to_string()).collect::<Vec<_>>().join("")).unwrap_or_default();
        app.banner = Some((format!("直前 {vname} {}R マクロ一致  4艇 {four}", it.race.rno), Instant::now()));
        if let Some(n) = app.notifier.as_ref() {
            n.send(&format!("【KyoteiMania】直前 {vname} {}R マクロ一致", it.race.rno), &alert_body(it, p, perms, Some(&app.mac.name), it.late.as_ref().is_some_and(|l| l.pred.is_some())));
        }
        if !app.muted {
            play(5, VOLUMES[app.vol]);
        }
        if app.jump_to.is_none() {
            app.jump_to = Some((it.race.venue, it.race.rno));
        }
    }
}

/// 直前情報の通知が出たら、マクロに当てはまるレースの一覧から、そのレースの詳細の画面へ移す(Esc で一覧に戻る。Z・C で、当てはまる次のレースへ)。
/// 見ている画面が一覧か詳細のときだけ(マクロの編集、ヘルプ、展開ボード、直前情報の画面は、動かさない)。
fn jump_to_notified(app: &mut App, store: &Store, perms: &[[usize; 3]]) {
    let Some((venue, rno)) = app.jump_to else { return };
    if !matches!(app.screen, Screen::Venues | Screen::Races | Screen::Detail) || app.input.is_some() || app.name_in.is_some() {
        if matches!(app.screen, Screen::Venues | Screen::Races | Screen::Detail) {
            return; // 入力の途中は、終わるまで待つ
        }
        app.jump_to = None;
        return;
    }
    app.jump_to = None;
    let (today, _) = jst_now();
    let Some(day) = store.days.get(&today) else { return };
    let list = race_list_m(day, true, None, false, None, Some((&app.mac, perms)));
    let Some(i) = list.iter().position(|it| it.race.venue == venue && it.race.rno == rno) else { return };
    app.day_ofs = 0;
    app.by_time = true;
    app.only_mac = true;
    app.only_b1 = false;
    app.upcoming = false;
    app.race_sel = i;
    app.frozen_from = None;
    app.screen = Screen::Detail;
}


fn main() {
    load_settings();
    unsafe {
        let h = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::signal(libc::SIGTERM, h);
        libc::signal(libc::SIGINT, h);
        libc::signal(libc::SIGHUP, h);
    }
    let mut fb = match Fb::open() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("kyoteimania: /dev/fb0: {e}");
            std::process::exit(1);
        }
    };
    let Some(text) = Text::load() else {
        eprintln!("kyoteimania: font not found: {FONT_PATH}");
        std::process::exit(1);
    };
    let (muted, vol) = (MUTED.load(Ordering::SeqCst), VOLUME.load(Ordering::SeqCst) as usize);
    let music = (!muted).then(|| bgm::Bgm::start(VOLUMES[vol]));
    let pr = model::params();
    let perms = model::perms();
    let mut keys = Keys::open();
    let store = Arc::new(Mutex::new(Store::default()));
    store.lock().unwrap().before = load_before(&jst_now().0);
    let refresh = Arc::new(AtomicBool::new(false));
    {
        let (s, r) = (store.clone(), refresh.clone());
        std::thread::spawn(move || loader(s, r));
        let s = store.clone();
        std::thread::spawn(move || before_worker(s));
    }
    {
        let s = store.clone();
        std::thread::spawn(move || odds_worker(s));
        let s = store.clone();
        std::thread::spawn(move || deadline_worker(s));
    }
    let mut app = App {
        screen: Screen::Venues,
        back: Screen::Venues,
        overlay_back: Screen::Venues,
        day_ofs: 0,
        venue_sel: 0,
        race_sel: 0,
        frozen_from: None,
        scroll: 0,
        detail_page: 0,
        marks: HashSet::new(),
        alerted: HashSet::new(), auto_try: HashMap::new(), odds_try: HashMap::new(), jump_to: None, auto_hour: std::collections::VecDeque::new(),
        banner: None,
        before_race: None, sim: None, before_goto_sim: false, sim_refetch: None,
        muted,
        vol,
        status: read_status(),
        help_page: 0,
        scratched: HashMap::new(),
        by_time: false,
        upcoming: false,
        only_b1: false,
        settings_sel: 0, about_page: 0,
        notifier: Some(notify::Notifier::start()), ncfg: notify::Config::load(), notify_sel: 0, text_in: None, banner_origin: None, banner_seen: None, banner_hold: false,
        mac: macros::Macro::default(),
        mac_stem: None,
        mac_on: false,
        mac_sel: 0,
        mac_part: 0,
        mac_scroll: 0,
        only_mac: false,
        input: None,
        name_in: None,
        anthy: None,
        load_names: vec![],
        del_armed: None, game: start_game::Game::default(), quiz: quiz::Quiz::default(), game_sel: 0, quiz_drop: false,
        load_sel: 0,
    };
    app.quiz.online = true;
    app.quiz.resume();
    macros::install_samples();
    // 前に使っていたマクロ(SD に保存したもの)を読み込んで使う
    if let Ok(stem) = std::fs::read_to_string(active_macro_path()) {
        if let Ok(m) = macros::load(stem.trim()) {
            app.mac = m;
            app.mac_stem = Some(stem.trim().to_string());
            app.mac_on = true;
        }
    }
    // 番組表は、この間も別のスレッドで読んでいる
    title::play(&mut fb, &text, &mut keys, music, || STOP.load(Ordering::SeqCst));
    let mut history_at = Instant::now() - Duration::from_secs(3600);
    let mut backlight = Backlight::new();
    let mut engine = engine::Engine::default();
    let mut last_input = Instant::now();
    let mut asleep = false;
    let mut status_at = Instant::now();
    let mut last_draw = Instant::now() - Duration::from_secs(10);
    while !STOP.load(Ordering::SeqCst) {
        let mut dirty = false;
        let mut pressed = keys.poll();
        let (round_screen, had_keys) = (app.screen, !pressed.is_empty());
        if !pressed.is_empty() {
            last_input = Instant::now();
            if asleep {
                asleep = false;
                backlight.on();
                pressed.clear();
                dirty = true;
            } else {
                app.banner_hold = false;
            }
        }
        let (today, _) = jst_now();
        for k in pressed {
            if !(app.screen == Screen::MacroLoad && k == KEY_D) {
                app.del_armed = None;
            }
            if k != KEY_N {
                app.quiz_drop = false;
            }
            // サンプルは編集できない(見る・使う・共有はできる)。直すときはコピーしてから
            if app.screen == Screen::Macro
                && app.input.is_none()
                && app.name_in.is_none()
                && app.mac_stem.as_deref().is_some_and(macros::is_sample)
                && (matches!(k, KEY_A | KEY_D | KEY_N | KEY_O | KEY_9 | KEY_0 | KEY_W)
                    || (matches!(k, KEY_Z | KEY_C | KEY_LEFT | KEY_RIGHT | KEY_ENTER) && app.mac_sel < app.mac.conds.len()))
            {
                app.banner = Some(("サンプルの条件は直せません。L の一覧で C でコピーしてから直します(通知などの設定は直せます)".into(), Instant::now()));
                continue;
            }
            dirty = true;
            let ymd = add_days(&today, app.day_ofs);
            // 通知の設定の入力(英数字と記号): ほかのキー操作より先に受ける
            if let Some(ti) = app.text_in.as_mut() {
                match k {
                    KEY_ESC => app.text_in = None,
                    KEY_BACKSPACE => {
                        ti.text.pop();
                    }
                    KEY_TAB => ti.caps = !ti.caps,
                    KEY_UP => ti.sym = (ti.sym + SYMBOLS.len() - 1) % SYMBOLS.len(),
                    KEY_DOWN => ti.sym = (ti.sym + 1) % SYMBOLS.len(),
                    KEY_SPACE => {
                        let c = SYMBOLS[ti.sym];
                        text_in_push(ti, c);
                    }
                    KEY_ENTER => {
                        let (field, text) = (ti.field, ti.text.trim().to_string());
                        app.text_in = None;
                        set_notify_field(&mut app.ncfg, field, text);
                        match app.ncfg.save() {
                            Ok(()) => app.banner = Some(("通知の設定を保存しました".into(), Instant::now())),
                            Err(e) => app.banner = Some((format!("通知の設定を保存できません: {e}"), Instant::now())),
                        }
                        if let Some(n) = app.notifier.as_ref() {
                            n.set_config(&app.ncfg);
                        }
                    }
                    _ => {
                        if let Some(c) = key_char(k) {
                            text_in_push(ti, c);
                        }
                    }
                }
                continue;
            }
            // 名前の入力(英数字とかな漢字): ほかのキー操作より先に受ける
            if let Some(ni) = app.name_in.as_mut() {
                use name_input::Key as NK;
                let conv = ni.converting();
                let nk = match k {
                    KEY_ESC => Some(NK::Esc),
                    KEY_BACKSPACE => Some(NK::Back),
                    KEY_ENTER => Some(NK::Enter),
                    KEY_TAB | KEY_CTRL_J => Some(NK::Tab),
                    KEY_SPACE => Some(NK::Space),
                    KEY_LEFT => Some(NK::Left),
                    KEY_RIGHT => Some(NK::Right),
                    KEY_UP => Some(NK::Up),
                    KEY_DOWN => Some(NK::Down),
                    KEY_Z if conv => Some(NK::Shrink),
                    KEY_C if conv => Some(NK::Grow),
                    _ => key_char(k).map(NK::Char),
                };
                if let Some(nk) = nk {
                    match ni.key(nk, &mut app.anthy) {
                        name_input::Done::Continue => {}
                        name_input::Done::Cancel => app.name_in = None,
                        name_input::Done::Accept(name) => {
                            app.name_in = None;
                            if !name.is_empty() {
                                app.mac.name = name;
                                // 名前を決めたら、そのまま保存する(W を押さなくてよい)
                                save_macro(&mut app);
                            }
                        }
                    }
                }
                continue;
            }
            // 打ち込みの欄: ほかのキー操作より先に受ける
            if let Some((kind, text)) = app.input.as_mut() {
                match k {
                    KEY_ESC => app.input = None,
                    KEY_BACKSPACE => {
                        text.pop();
                    }
                    KEY_ENTER => {
                        let (kind, text) = (*kind, text.clone());
                        app.input = None;
                        match kind {
                            Input::Code => match macros::from_share_code(&text) {
                                Ok(m) => {
                                    app.mac = m;
                                    app.mac_stem = None;
                                    app.mac_sel = 0;
                                    app.banner = Some(("共有コードを読み込みました(W で SD に保存)".into(), Instant::now()));
                                }
                                Err(e) => app.banner = Some((e.into(), Instant::now())),
                            },
                        }
                    }
                    _ => {
                        if let Some(c) = key_char(k) {
                            if text.chars().count() < 90 {
                                text.push(c);
                            }
                        }
                    }
                }
                continue;
            }
            if app.screen == Screen::Sim && app.sim.as_ref().is_some_and(|c| c.sess.typing.is_some()) {
                // スタートのタイミングを数字で打ち込んでいる間
                if let Some(cx) = app.sim.as_mut() {
                    match k {
                        2..=10 => cx.sess.type_digit(k as u32 - 1),
                        KEY_0 => cx.sess.type_digit(0),
                        KEY_F => cx.sess.toggle_flying(),
                        KEY_ENTER => cx.sess.confirm_typing(),
                        KEY_ESC => cx.sess.typing = None,
                        KEY_BACKSPACE => {
                            if let Some(t) = cx.sess.typing.as_mut() {
                                if t.digits.pop().is_none() {
                                    cx.sess.typing = None;
                                }
                            }
                        }
                        _ => {}
                    }
                    if cx.sess.typing.as_ref().is_some_and(|t| t.digits.len() >= 2) {
                        cx.sess.confirm_typing();
                    }
                }
                continue;
            }
            match (app.screen, k) {
                (_, KEY_Q) => STOP.store(true, Ordering::SeqCst),
                (_, KEY_M) => {
                    app.muted = !app.muted;
                    MUTED.store(app.muted, Ordering::SeqCst);
                    save_settings();
                }
                (_, KEY_V) => {
                    app.vol = (app.vol + 1) % VOLUMES.len();
                    VOLUME.store(app.vol as u32, Ordering::SeqCst);
                    save_settings();
                    // ミニゲームで走っている間は、唸りの大きさで分かるので、確認の音は鳴らさない
                    if !app.muted && !(app.screen == Screen::Game && app.game.running()) {
                        play(SOUND_CHECK, VOLUMES[app.vol]);
                    }
                }
                (sc, KEY_R) if sc != Screen::Before && sc != Screen::Sim => refresh.store(true, Ordering::SeqCst),
                (Screen::Help, KEY_ESC | KEY_BACKSPACE | KEY_H) => app.screen = app.overlay_back,
                (Screen::Help, KEY_LEFT | KEY_Z) => app.help_page = app.help_page.saturating_sub(1),
                (Screen::Help, KEY_RIGHT | KEY_C) => app.help_page = (app.help_page + 1).min(HELP_PAGES - 1),
                (Screen::Settings, KEY_ESC | KEY_BACKSPACE | KEY_P) => app.screen = app.overlay_back,
                (Screen::Settings, KEY_UP | KEY_F) => app.settings_sel = app.settings_sel.saturating_sub(1),
                (Screen::Settings, KEY_DOWN | KEY_X) => app.settings_sel = (app.settings_sel + 1).min(3),
                (Screen::Settings, KEY_ENTER | KEY_LEFT | KEY_RIGHT | KEY_Z | KEY_C) if app.settings_sel == 3 => {
                    app.notify_sel = 0;
                    app.screen = Screen::Notify;
                }
                (Screen::Notify, KEY_ESC | KEY_BACKSPACE | KEY_P) => app.screen = Screen::Settings,
                (Screen::Notify, KEY_UP | KEY_F) => app.notify_sel = app.notify_sel.saturating_sub(1),
                (Screen::Notify, KEY_DOWN | KEY_X) => app.notify_sel = (app.notify_sel + 1).min(NOTIFY_ROWS.len() - 1),
                (Screen::Notify, KEY_ENTER | KEY_RIGHT | KEY_C) => {
                    if app.notify_sel == NOTIFY_ROWS.len() - 1 {
                        match app.notifier.as_ref() {
                            Some(n) if n.has_channels() => {
                                n.test();
                                app.banner = Some(("試験の通知を送りました。結果は、各行の下に出ます".into(), Instant::now()));
                            }
                            _ => app.banner = Some(("送り先がありません。トークンと宛先の両方を入れてください".into(), Instant::now())),
                        }
                    } else {
                        let text = notify_field(&app.ncfg, app.notify_sel).to_string();
                        app.text_in = Some(TextIn { field: app.notify_sel, text, caps: false, sym: 0 });
                    }
                }
                (Screen::About, KEY_ESC | KEY_BACKSPACE | KEY_N) => app.screen = app.back,
                (Screen::About, KEY_LEFT | KEY_Z) => app.about_page = app.about_page.saturating_sub(1),
                (Screen::About, KEY_RIGHT | KEY_C | KEY_ENTER) => app.about_page = (app.about_page + 1).min(ABOUT_PAGES - 1),
                (Screen::Settings, KEY_ENTER | KEY_LEFT | KEY_RIGHT | KEY_Z | KEY_C) if app.settings_sel == 2 => {
                    let dir = if matches!(k, KEY_LEFT | KEY_Z) { -1 } else { 1 };
                    SLEEP_SECS.store(next_sleep(SLEEP_SECS.load(Ordering::SeqCst), dir), Ordering::SeqCst);
                    save_settings();
                }
                (Screen::Settings, KEY_ENTER | KEY_LEFT | KEY_RIGHT | KEY_Z | KEY_C) if app.settings_sel == 1 => {
                    WIFI_RESET.fetch_xor(true, Ordering::SeqCst);
                    save_settings();
                }
                (Screen::Settings, KEY_ENTER | KEY_LEFT | KEY_RIGHT | KEY_Z | KEY_C) => {
                    let on = !CACHE_SD.load(Ordering::SeqCst);
                    CACHE_SD.store(on, Ordering::SeqCst);
                    save_settings();
                    if !on {
                        // しないに戻したら、SDに残っていた番組表と表を消す(期別成績は残す)
                        let _ = std::fs::remove_dir_all(sd_cache_dir().join("prog"));
                        let _ = std::fs::remove_dir_all(sd_cache_dir().join("table"));
                    }
                    // 置き場所が変わるので、読み込み済みのファイルを書き直す
                    if on {
                        RESAVE.store(true, Ordering::SeqCst);
                    }
                }
                (Screen::MacroShare, KEY_ESC | KEY_BACKSPACE) => app.screen = Screen::Macro,
                (Screen::MacroLoad, KEY_ESC | KEY_BACKSPACE) => app.screen = Screen::Macro,
                (Screen::MacroLoad, KEY_UP | KEY_F) => app.load_sel = app.load_sel.saturating_sub(1),
                (Screen::MacroLoad, KEY_DOWN | KEY_X) => app.load_sel = (app.load_sel + 1).min(app.load_names.len().saturating_sub(1)),
                (Screen::MacroLoad, KEY_ENTER) => {
                    if let Some((stem, _)) = app.load_names.get(app.load_sel).cloned() {
                        match macros::load(&stem) {
                            Ok(m) => {
                                app.mac = m;
                                app.mac_stem = Some(stem.clone());
                                app.mac_on = true;
                                app.mac_sel = 0;
                                save_active_macro(Some(&stem));
                                app.screen = Screen::Macro;
                            }
                            Err(e) => app.banner = Some((format!("読み込めません: {e}"), Instant::now())),
                        }
                    }
                }
                (Screen::MacroLoad, KEY_C) => {
                    if let Some((stem, _)) = app.load_names.get(app.load_sel).cloned() {
                        match macros::copy(&stem) {
                            Ok(new) => {
                                app.load_names = macros::list_named();
                                app.load_sel = app.load_names.iter().position(|(s, _)| *s == new).unwrap_or(0);
                                app.banner = Some(("コピーしました(Enter で読み込んで編集)".into(), Instant::now()));
                            }
                            Err(e) => app.banner = Some((format!("コピーできません: {e}"), Instant::now())),
                        }
                    }
                }
                (Screen::MacroLoad, KEY_D) => {
                    if let Some((stem, _)) = app.load_names.get(app.load_sel).cloned() {
                        if macros::is_sample(&stem) {
                            app.banner = Some(("サンプルは消せません".into(), Instant::now()));
                            continue;
                        }
                        if app.del_armed.as_deref() != Some(stem.as_str()) {
                            app.del_armed = Some(stem);
                            continue;
                        }
                        app.del_armed = None;
                        macros::remove(&stem);
                        if app.mac_stem.as_deref() == Some(stem.as_str()) {
                            app.mac_stem = None;
                            save_active_macro(None);
                        }
                        app.load_names = macros::list_named();
                        app.load_sel = app.load_sel.min(app.load_names.len().saturating_sub(1));
                    }
                }
                (Screen::Macro, KEY_ESC | KEY_BACKSPACE) => app.screen = app.back,
                (Screen::Macro, KEY_UP | KEY_F) => {
                    app.mac_sel = app.mac_sel.saturating_sub(1);
                    app.mac_part = 0;
                }
                (Screen::Macro, KEY_DOWN | KEY_X) => {
                    app.mac_sel = (app.mac_sel + 1).min(macro_rows(&app).saturating_sub(1));
                    app.mac_part = 0;
                }
                (Screen::Macro, KEY_ENTER) => {
                    let nc = app.mac.conds.len();
                    if app.mac_sel < nc {
                        app.mac_part = match app.mac_part { 0 => 2, 2 => 1, _ => 0 }; // 項目 → 値 → 比べ方(画面の並び)
                    } else {
                        toggle_action(&mut app.mac.actions, app.mac_sel - nc);
                        save_sample_actions(&mut app);
                    }
                }
                (Screen::Macro, KEY_LEFT | KEY_Z | KEY_RIGHT | KEY_C) => {
                    let dir = if matches!(k, KEY_RIGHT | KEY_C) { 1 } else { -1 };
                    let nc = app.mac.conds.len();
                    let part = app.mac_part;
                    if let Some(c) = app.mac.conds.get_mut(app.mac_sel) {
                        match part {
                            0 => c.next_field(dir),
                            1 => c.next_op(dir),
                            _ => c.step(dir),
                        }
                    } else if app.mac_sel >= nc {
                        toggle_action(&mut app.mac.actions, app.mac_sel - nc);
                        save_sample_actions(&mut app);
                    }
                }
                (Screen::Macro, KEY_A) => {
                    let at = (app.mac_sel + 1).min(app.mac.conds.len());
                    app.mac.conds.insert(at, macros::Cond::new(macros::Field::Star));
                    app.mac_sel = at;
                    app.mac_part = 0;
                }
                (Screen::Macro, KEY_D) => {
                    if app.mac_sel < app.mac.conds.len() {
                        app.mac.conds.remove(app.mac_sel);
                    }
                }
                (Screen::Macro, KEY_N) => app.name_in = Some(name_input::NameInput::new(&app.mac.name)),
                (Screen::Macro, KEY_I) => app.input = Some((Input::Code, String::new())),
                (Screen::Macro, KEY_K) => app.screen = Screen::MacroShare,
                (Screen::Macro, KEY_W) => save_macro(&mut app),
                (Screen::Macro, KEY_O) => {
                    // 2 つ目からの条件: 前の条件と AND / OR のどちらでつなぐか
                    if app.mac_sel > 0 && app.mac_sel < app.mac.conds.len() {
                        let c = &mut app.mac.conds[app.mac_sel];
                        c.or = !c.or;
                    }
                }
                (Screen::Macro, KEY_9 | KEY_0) => {
                    // 選んでいる条件の前の「(」・後ろの「)」の数を 0〜3 で回す
                    if let Some(c) = app.mac.conds.get_mut(app.mac_sel) {
                        let n = if k == KEY_9 { &mut c.open } else { &mut c.close };
                        *n = (*n + 1) % 4;
                    }
                }
                (Screen::Macro, KEY_E) => {
                    // 新しいマクロを作る(今のマクロは使うのをやめる)
                    app.mac = macros::Macro::default();
                    app.mac_stem = None;
                    app.mac_sel = 0;
                    app.mac_part = 0;
                    if app.mac_on {
                        app.mac_on = false;
                        save_active_macro(None);
                    }
                    app.banner = Some(("新しいマクロ: 条件を組み、N で名前、W で保存".into(), Instant::now()));
                }
                (Screen::Macro, KEY_L) => {
                    app.load_names = macros::list_named();
                    app.load_sel = 0;
                    app.screen = Screen::MacroLoad;
                }
                (Screen::Macro, KEY_G) => {
                    app.mac_on = !app.mac_on;
                    if !app.mac_on {
                        app.only_mac = false;
                    }
                    save_active_macro(if app.mac_on { app.mac_stem.as_deref() } else { None });
                }
                (s @ (Screen::Venues | Screen::Races | Screen::Detail), KEY_G) => {
                    app.back = s;
                    app.screen = Screen::Macro;
                }
                (s @ (Screen::Venues | Screen::Races | Screen::Detail), KEY_N) => {
                    app.back = s;
                    app.about_page = 0;
                    app.screen = Screen::About;
                }
                (s @ (Screen::Venues | Screen::Races | Screen::Detail), KEY_Y) => {
                    app.back = s;
                    app.game.best = app.game.best.or_else(start_game::load_best);
                    app.quiz.best = app.quiz.best.or_else(quiz::load_best);
                    app.screen = Screen::GameMenu;
                }
                (Screen::GameMenu, KEY_ESC | KEY_BACKSPACE | KEY_Y) => app.screen = app.back,
                (Screen::GameMenu, KEY_UP | KEY_F | KEY_LEFT | KEY_Z) => app.game_sel = app.game_sel.saturating_sub(1),
                (Screen::GameMenu, KEY_DOWN | KEY_X | KEY_RIGHT | KEY_C) => app.game_sel = (app.game_sel + 1).min(quiz::GAMES.len() - 1),
                (Screen::GameMenu, KEY_N) if app.game_sel == 1 && app.quiz.playing() => {
                    // 途中のゲームを消すので、2 度押しで決める
                    if app.quiz_drop {
                        app.quiz.abandon();
                        app.screen = Screen::Quiz;
                    }
                    app.quiz_drop = !app.quiz_drop;
                }
                (Screen::GameMenu, KEY_ENTER | KEY_SPACE) => app.screen = if app.game_sel == 0 { Screen::Game } else { Screen::Quiz },
                (Screen::Quiz, KEY_ESC) => app.screen = Screen::GameMenu,
                (Screen::Quiz, KEY_LEFT | KEY_Z | KEY_RIGHT | KEY_C) => app.quiz.turn(matches!(k, KEY_RIGHT | KEY_C)),
                (Screen::Quiz, KEY_BACKSPACE) => app.quiz.erase(),
                (Screen::Quiz, 2..=7) => app.quiz.digit(k as usize - 2),
                (Screen::Quiz, KEY_ENTER | KEY_SPACE) => {
                    app.quiz.press(Instant::now(), || store.lock().unwrap().pv.clone());
                    if std::mem::take(&mut app.quiz.new_best_unsaved) {
                        app.quiz.best.into_iter().for_each(quiz::save_best);
                    }
                }
                (Screen::Game, KEY_ESC | KEY_BACKSPACE) => app.screen = Screen::GameMenu,
                (Screen::Game, KEY_LEFT | KEY_Z | KEY_RIGHT | KEY_C) => app.game.choose(matches!(k, KEY_RIGHT | KEY_C)),
                (Screen::Game, KEY_ENTER | KEY_SPACE) => {
                    let at = keys.pressed_at.iter().find(|p| p.0 == k).map_or_else(Instant::now, |p| p.1);
                    app.game.press(at);
                    if std::mem::take(&mut app.game.new_best_unsaved) {
                        app.game.best.into_iter().for_each(start_game::save_best);
                    }
                }
                (s, KEY_P) => {
                    remember_overlay_origin(&mut app, s);
                    app.screen = Screen::Settings;
                }
                (s, KEY_H) => {
                    remember_overlay_origin(&mut app, s);
                    app.screen = Screen::Help;
                    app.help_page = 0;
                }
                (Screen::Venues, KEY_ESC | KEY_BACKSPACE) => STOP.store(true, Ordering::SeqCst),
                (Screen::Venues, KEY_UP | KEY_F) => app.venue_sel = app.venue_sel.saturating_sub(1),
                (Screen::Venues, KEY_DOWN | KEY_X) => app.venue_sel += 1,
                (Screen::Venues, KEY_TAB) => {
                    // 全場のレースを時間順に並べた一覧へ。今日は、今の時刻以降のレースだけから始める
                    app.by_time = true;
                    app.only_b1 = false;
                    app.upcoming = app.day_ofs == 0;
                    app.screen = Screen::Races;
                    app.scroll = 0;
                    app.race_sel = 0;
                }
                (Screen::Races, KEY_TAB) => {
                    let (_, sod) = jst_now();
                    let st = store.lock().unwrap();
                    if app.by_time && app.only_mac {
                        // マクロの一覧から、場の一覧へ
                        app.by_time = false;
                        app.only_mac = false;
                        app.screen = Screen::Venues;
                        app.scroll = 0;
                    } else if app.by_time && app.only_b1 && app.mac_on && app.mac.actions.list {
                        // 黄色の★だけから、マクロに当てはまるレースの一覧へ
                        app.only_b1 = false;
                        app.only_mac = true;
                        app.race_sel = 0;
                        app.scroll = 0;
                    } else if app.by_time && app.only_b1 {
                        // 黄色の★だけから、場の一覧へ
                        app.by_time = false;
                        app.only_b1 = false;
                        app.screen = Screen::Venues;
                        app.scroll = 0;
                    } else if app.by_time && !app.upcoming {
                        // 全レースの時間順から、黄色の★だけの時間順へ(今日は、これからのレースから始める)
                        let mut sel = 0;
                        if app.day_ofs == 0 {
                            if let Some(day) = st.days.get(&ymd) {
                                sel = race_list(day, true, None, true, None).iter().position(|it| deadline_sec(&it.race).map(|d| d - sod > -60).unwrap_or(false)).unwrap_or(0);
                            }
                        }
                        app.only_b1 = true;
                        app.race_sel = sel;
                        app.scroll = 0;
                    } else if app.by_time {
                        // 「これから」から、全レースの時間順へ(今のレースの近くを選ぶ)
                        let mut sel = 0;
                        if let Some(day) = st.days.get(&ymd) {
                            let now = race_list(day, true, Some(sod), false, None).first().map(|it| (it.race.venue, it.race.rno));
                            if let Some(c) = now {
                                sel = race_list(day, true, None, false, None).iter().position(|it| (it.race.venue, it.race.rno) == c).unwrap_or(0);
                            }
                        }
                        app.upcoming = false;
                        app.race_sel = sel;
                        app.scroll = 0;
                    } else {
                        // 場ごとの一覧から、全レースの時間順の一覧へ(同じレースを選んだまま)
                        let mut sel = 0;
                        if let Some(day) = st.days.get(&ymd) {
                            let vs = venues_of(day);
                            if let Some(v) = vs.get(app.venue_sel) {
                                let cur = race_list(day, false, None, false, Some(*v)).get(app.race_sel).map(|it| (it.race.venue, it.race.rno));
                                if let Some(c) = cur {
                                    sel = race_list(day, true, None, false, None).iter().position(|it| (it.race.venue, it.race.rno) == c).unwrap_or(0);
                                }
                            }
                        }
                        app.by_time = true;
                        app.upcoming = false;
                        app.only_b1 = false;
                        app.race_sel = sel;
                        app.scroll = 0;
                    }
                }
                (Screen::Venues, KEY_ENTER) => {
                    app.by_time = false;
                    app.only_b1 = false;
                    app.screen = Screen::Races;
                    app.scroll = 0;
                    // その日の次のレースから始める
                    let st = store.lock().unwrap();
                    if let Some(day) = st.days.get(&ymd) {
                        let vs = venues_of(day);
                        if let Some(v) = vs.get(app.venue_sel) {
                            let (_, sod) = jst_now();
                            let its: Vec<&Item> = day.items.iter().filter(|it| it.race.venue == *v).collect();
                            app.race_sel = if app.day_ofs == 0 {
                                its.iter().position(|it| deadline_sec(&it.race).map(|d| d > sod).unwrap_or(false)).unwrap_or(0)
                            } else {
                                0
                            };
                        }
                    }
                }
                (Screen::Venues | Screen::Races, KEY_T | KEY_A | KEY_LEFT | KEY_Z | KEY_RIGHT | KEY_C) => {
                    let ofs = match k {
                        KEY_T => 0,
                        KEY_A => 1,
                        KEY_LEFT | KEY_Z => app.day_ofs - 1,
                        _ => app.day_ofs + 1,
                    };
                    let st = store.lock().unwrap();
                    switch_day(&mut app, &st, &today, ofs);
                }
                (Screen::Races, KEY_ESC | KEY_BACKSPACE) => {
                    app.by_time = false;
                    app.only_b1 = false;
                    app.only_mac = false;
                    app.screen = Screen::Venues;
                    app.scroll = 0;
                }
                (Screen::Races, KEY_UP | KEY_F) => app.race_sel = app.race_sel.saturating_sub(1),
                (Screen::Races, KEY_DOWN | KEY_X) => app.race_sel += 1,
                (Screen::Races, KEY_ENTER) => {
                    app.frozen_from = from_now(&app, jst_now().1);
                    app.screen = Screen::Detail;
                }
                (Screen::Detail, KEY_ESC | KEY_BACKSPACE) => app.screen = Screen::Races,
                (Screen::Detail, KEY_UP | KEY_F) => app.race_sel = app.race_sel.saturating_sub(1),
                (Screen::Detail, KEY_DOWN | KEY_X) => app.race_sel += 1,
                (Screen::Detail, KEY_LEFT | KEY_Z) => app.detail_page = (app.detail_page + DETAIL_PAGES - 1) % DETAIL_PAGES,
                (Screen::Detail, KEY_RIGHT | KEY_C) => app.detail_page = (app.detail_page + 1) % DETAIL_PAGES,
                (Screen::Detail, KEY_I) => {
                    // 直前情報(展示のあとのページ)。今日と過去のレース。取るのは、押したレースの 1 ページ
                    if app.day_ofs > 0 {
                        app.banner = Some(("明日以降のレースの直前情報は、まだありません".into(), Instant::now()));
                    } else {
                        let st = store.lock().unwrap();
                        if let Some(day) = st.days.get(&ymd) {
                            let vs = venues_of(day);
                            if let Some(v) = vs.get(app.venue_sel) {
                                let its = race_list_m(day, app.by_time, from_now(&app, jst_now().1), app.only_b1, Some(*v), mac_filter(&app, &perms));
                                if let Some(it) = its.get(app.race_sel) {
                                    let key = format!("{ymd}-{}-{}", it.race.venue, it.race.rno);
                                    // 展示のあとの直前情報が、60 秒以内に取れていればそれを使う。展示の前に取ったもの(展示タイムが空)や、古いものは、再取得する
                                    let again = st.before.get(&key).is_some_and(|s| s.pending || (s.info.as_ref().is_some_and(|i| i.complete()) && s.at.is_some_and(|t| t.elapsed() < Duration::from_secs(60))));
                                    app.before_race = Some((ymd.clone(), it.race.venue, it.race.rno, venue_name(it.race.venue).to_string()));
                                    app.screen = Screen::Before;
                                    app.before_goto_sim = true;
                                    if !again {
                                        if let Ok(mut g) = BEFORE_REQ.lock() {
                                            *g = Some((ymd.clone(), it.race.venue, it.race.rno));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                (Screen::Detail, KEY_O) => {
                    // 3 連単オッズを 1 回読む(保存しない)。予想した確定のオッズと EV を、厳選の買い目に出す
                    let mut st = store.lock().unwrap();
                    let found = st.days.get(&ymd).and_then(|day| {
                        let vs = venues_of(day);
                        let v = vs.get(app.venue_sel)?;
                        let its = race_list_m(day, app.by_time, from_now(&app, jst_now().1), app.only_b1, Some(*v), mac_filter(&app, &perms));
                        its.get(app.race_sel).map(|it| (it.race.venue, it.race.rno))
                    });
                    if let Some((venue, rno)) = found {
                        let e = st.odds.entry(format!("{ymd}-{venue}-{rno}")).or_default();
                        if !e.pending {
                            e.pending = true;
                            if let Ok(mut g) = ODDS_REQ.lock() {
                                *g = Some((ymd.clone(), venue, rno));
                            }
                        }
                    }
                }
                (Screen::Detail, KEY_E) => {
                    // 展開シミュレータ(前日の予想の入力は、番組表と期別成績だけ。直前情報は、取れていれば使う)
                    let st = store.lock().unwrap();
                    if let Some(day) = st.days.get(&ymd) {
                        let vs = venues_of(day);
                        if let Some(v) = vs.get(app.venue_sel) {
                            let its = race_list_m(day, app.by_time, from_now(&app, jst_now().1), app.only_b1, Some(*v), mac_filter(&app, &perms));
                            if let Some(it) = its.get(app.race_sel) {
                                match sim_ctx_for(it, &ymd) {
                                    Some(cx) => {
                                        app.sim = Some(cx);
                                        app.screen = Screen::Sim;
                                    }
                                    None => app.banner = Some(("このレースは番組表を読めなかったため、展開を出せません".into(), Instant::now())),
                                }
                            }
                        }
                    }
                }
                (Screen::Before, KEY_E) => {
                    // 直前情報を受け取ったあと、そのまま展開へ(受け取った直前情報を使う)
                    let st = store.lock().unwrap();
                    if let Some((d, v, r, _)) = app.before_race.clone() {
                        let it = st.days.get(&d).and_then(|day| day.items.iter().find(|it| it.race.venue == v && it.race.rno == r));
                        match it.and_then(|it| sim_ctx_for(it, &d)) {
                            Some(cx) => {
                                app.sim = Some(cx);
                                app.screen = Screen::Sim;
                            }
                            None => app.banner = Some(("このレースは番組表を読めなかったため、展開を出せません".into(), Instant::now())),
                        }
                    }
                }
                (Screen::Sim, KEY_ESC | KEY_BACKSPACE) => app.screen = Screen::Detail,
                (Screen::Sim, 2..=7) => {
                    if let Some(cx) = app.sim.as_mut() {
                        cx.sess.sel = (k - 2) as usize;
                    }
                }
                (Screen::Sim, KEY_UP | KEY_F | KEY_DOWN | KEY_X) => {
                    let delta = if matches!(k, KEY_UP | KEY_F) { -1 } else { 1 };
                    let st = store.lock().unwrap();
                    if let Some(cx) = app.sim.as_mut() {
                        let d = direct_of(&st, &cx.key);
                        cx.sess.move_course(delta, d.as_ref());
                    }
                }
                (Screen::Sim, KEY_LEFT | KEY_Z) => {
                    if let Some(cx) = app.sim.as_mut() {
                        let n = (cx.sess.stage + 5) % 6;
                        cx.go(n);
                    }
                }
                (Screen::Sim, KEY_RIGHT | KEY_C | KEY_TAB) => {
                    if let Some(cx) = app.sim.as_mut() {
                        let n = (cx.sess.stage + 1) % 6;
                        cx.go(n);
                    }
                }
                (Screen::Sim, KEY_S | KEY_ENTER) => {
                    if let Some(cx) = app.sim.as_mut() {
                        cx.sess.start_typing();
                    }
                }
                (Screen::Sim, KEY_R) => {
                    if let Some(cx) = app.sim.as_mut() {
                        cx.sess.reset();
                    }
                }
                (Screen::Sim, KEY_D) => {
                    // 直前情報を使う/使わない。まだ取っていなければ、取る(今日と過去のレース)
                    let st = store.lock().unwrap();
                    if let Some(cx) = app.sim.as_mut() {
                        let have = st.before.get(&cx.key).is_some_and(|b| b.info.is_some());
                        if have {
                            cx.sess.use_direct = !cx.sess.use_direct;
                        } else if app.day_ofs > 0 {
                            app.banner = Some(("明日以降のレースの直前情報は、まだありません".into(), Instant::now()));
                        } else {
                            cx.sess.use_direct = true;
                            let pending = st.before.get(&cx.key).is_some_and(|b| b.pending);
                            if !pending {
                                if let Ok(mut g) = BEFORE_REQ.lock() {
                                    *g = Some((cx.ymd.clone(), cx.venue, cx.rno));
                                }
                            }
                            app.banner = Some(("直前情報を取っています".into(), Instant::now()));
                        }
                    }
                }
                (Screen::Sim, KEY_I) => {
                    // 直前情報を再取得する(展示の前に取ったあとや、時間がたったあとに。再取得の間隔は取得の側で守る)
                    let st = store.lock().unwrap();
                    if let Some(cx) = app.sim.as_ref() {
                        if app.day_ofs > 0 {
                            app.banner = Some(("明日以降のレースの直前情報は、まだありません".into(), Instant::now()));
                        } else if st.before.get(&cx.key).is_some_and(|b| b.pending) {
                            app.banner = Some(("直前情報を取っています".into(), Instant::now()));
                        } else {
                            if let Ok(mut g) = BEFORE_REQ.lock() {
                                *g = Some((cx.ymd.clone(), cx.venue, cx.rno));
                            }
                            app.sim_refetch = Some(st.before.get(&cx.key).map(|b| b.seq).unwrap_or(0));
                            app.banner = Some(("直前情報を再取得しています".into(), Instant::now()));
                        }
                    }
                }
                (Screen::Before, KEY_ESC | KEY_BACKSPACE) => app.screen = Screen::Detail,
                (Screen::Before, KEY_R) => {
                    if let Some((d, v, r, _)) = &app.before_race {
                        if let Ok(mut g) = BEFORE_REQ.lock() {
                            *g = Some((d.clone(), *v, *r));
                        }
                    }
                }
                (Screen::Detail, 2..=7) => {
                    let j = (k - 2) as usize; // KEY_1 = 2 .. KEY_6 = 7
                    let st = store.lock().unwrap();
                    if let Some(day) = st.days.get(&ymd) {
                        let vs = venues_of(day);
                        if let Some(v) = vs.get(app.venue_sel) {
                            let its = race_list_m(day, app.by_time, from_now(&app, jst_now().1), app.only_b1, Some(*v), mac_filter(&app, &perms));
                            if let Some(it) = its.get(app.race_sel) {
                                let e = app.scratched.entry(race_key(&ymd, &it.race)).or_default();
                                if let Some(pos) = e.iter().position(|x| *x == j) {
                                    e.remove(pos);
                                } else if e.len() < 2 {
                                    e.push(j);
                                }
                            }
                        }
                    }
                }
                (Screen::Races | Screen::Detail, KEY_S) => {
                    let st = store.lock().unwrap();
                    if let Some(day) = st.days.get(&ymd) {
                        let vs = venues_of(day);
                        if let Some(v) = vs.get(app.venue_sel) {
                            let its = race_list_m(day, app.by_time, from_now(&app, jst_now().1), app.only_b1, Some(*v), mac_filter(&app, &perms));
                            if let Some(it) = its.get(app.race_sel) {
                                let key = race_key(&ymd, &it.race);
                                if !app.marks.remove(&key) {
                                    app.marks.insert(key);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if app.screen == Screen::Game {
            // 針が動いている間は、毎回描き直す
            dirty |= app.game.running();
            if app.game.running() {
                last_input = Instant::now(); // 針を待っている間は、画面を暗くしない
            }
            for &(_, at) in keys.released_at.iter().filter(|r| matches!(r.0, KEY_ENTER | KEY_SPACE)) {
                app.game.release(at);
            }
            app.game.tick(Instant::now());
        } else {
            app.game.leave();
        }
        let quiz_on = app.screen == Screen::Quiz && app.quiz.running();
        if app.screen == Screen::Quiz {
            dirty |= quiz_on;
            if quiz_on {
                last_input = Instant::now(); // 再生の間は、画面を暗くしない
            }
            dirty |= app.quiz.tick(Instant::now());
        }
        if app.quiz.save_due {
            app.quiz.store();
        }
        if std::mem::take(&mut app.quiz.cheer) && !app.muted {
            play(SOUND_HIT, VOLUMES[app.vol]);
        }
        let vol = if app.muted { 0.0 } else { VOLUMES[app.vol] };
        let quiz_sound = if app.screen == Screen::Quiz { app.quiz.sound() } else { None };
        engine.update(app.game.sound(Instant::now()).or(quiz_sound).map(|(rev, g)| (rev, g * vol)));
        let mut st = store.lock().unwrap();
        // 画面に出している日(今回のキー処理のあと)。読み込み側は過去の日を、表示している間だけ取得する
        st.view = add_days(&jst_now().0, app.day_ofs);
        settle_banner(&mut app, round_screen, had_keys);
        let before = app.banner.as_ref().map(|b| b.1);
        check_alerts(&mut app, &st, &perms);
        check_late_alerts(&mut app, &st, &perms);
        jump_to_notified(&mut app, &st, &perms);
        auto_before(&mut app, &st, &perms);
        auto_odds(&mut app, &st);
        // マクロの成績を、結果がそろった昨日の分だけ SD に残す(変わったときだけ書く)
        if app.mac_on && app.mac.actions.tally && history_at.elapsed() >= Duration::from_secs(60) {
            history_at = Instant::now();
            if let Some(stem) = app.mac_stem.clone() {
                // 昨日だけ。手で開いた過去の日は SD カードに書かない
                let yesterday = add_days(&today, -1);
                for (d, day) in st.days.iter().filter(|(d, day)| d.as_str() < today.as_str() && **d >= yesterday && day.results.is_some()) {
                    let r = macro_day_result(&app, day, &perms);
                    if r.races > 0 {
                        macros::record(&stem, d, &r);
                    }
                }
            }
        }
        if app.banner.as_ref().map(|b| b.1) != before {
            // 通知が来たら画面を点け、暗くするまでの時間を最初から数える。暗い間に来た通知は、気づくまで出しておく
            last_input = Instant::now();
            app.banner_hold |= asleep;
            asleep = false;
            backlight.on();
            dirty = true;
        }
        if status_at.elapsed() >= Duration::from_secs(10) {
            app.status = read_status();
            status_at = Instant::now();
        }
        if !asleep && sleep_after().is_some_and(|d| last_input.elapsed() >= d) {
            asleep = true;
            backlight.off();
        }
        // I で直前情報を取りに行ったときは、受け取れたら、そのまま展開の画面へ進む(取れなかったら、画面にとどまって理由を見せる)
        // 展開の画面での再取得が終わったら、結果を知らせる(新しい直前情報が取れたか、取れなかった理由)
        if let Some(seq0) = app.sim_refetch {
            match (app.screen, app.sim.as_ref().and_then(|cx| st.before.get(&cx.key))) {
                (Screen::Sim, Some(b)) if b.seq > seq0 && !b.pending => {
                    app.sim_refetch = None;
                    // 間隔の待ちで断られたときは、カウントダウンを出すので、知らせは出さない
                    if wait_left(Some(b)).is_none() {
                        let msg = b.note.clone().unwrap_or_else(|| "直前情報を再取得しました".into());
                        app.banner = Some((msg, Instant::now()));
                    }
                }
                (Screen::Sim, _) => {}
                _ => app.sim_refetch = None,
            }
        }
        let mut went = false;
        if app.before_goto_sim && app.screen == Screen::Before {
            if let Some((d, v, r, _)) = app.before_race.clone() {
                match st.before.get(&format!("{d}-{v}-{r}")) {
                    Some(b) if b.info.as_ref().is_some_and(|i| i.complete()) && !b.pending => {
                        app.before_goto_sim = false;
                        let it = st.days.get(&d).and_then(|day| day.items.iter().find(|it| it.race.venue == v && it.race.rno == r));
                        if let Some(cx) = it.and_then(|it| sim_ctx_for(it, &d)) {
                            app.sim = Some(cx);
                            app.screen = Screen::Sim;
                            went = true;
                        }
                    }
                    Some(b) if !b.pending && b.note.is_some() => app.before_goto_sim = false,
                    _ => {}
                }
            }
        } else if app.screen != Screen::Before {
            app.before_goto_sim = false;
        }
        if !asleep && (dirty || went || last_draw.elapsed() >= Duration::from_millis(500) || (FOOT_SCROLL.load(Ordering::Relaxed) && last_draw.elapsed() >= Duration::from_millis(100))) {
            draw(&mut fb, &text, &mut app, &st, &pr, &perms);
            drop(st);
            fb.flush();
            last_draw = Instant::now();
        } else {
            drop(st);
        }
        std::thread::sleep(Duration::from_millis(if app.game.running() { 5 } else if quiz_on { 15 } else { 40 }));
    }
    app.quiz.store(); // 選びかけの買い目も残す
    // ランチャーの画面が戻るまで数秒かかるので、黒い画面のままにせず、終了していることを出しておく
    backlight.on();
    fb.clear(BG);
    let msg = "終了しています…";
    let (x, y) = ((fb.w as f32 - text.width(msg, 16.0)) / 2.0, fb.h as f32 / 2.0 - 10.0);
    text.draw(&mut fb, x, y, msg, 16.0, DIM);
    fb.flush();
}

/// 画面のプレビュー(通常は実行しない)。端末なしでマクロの画面とマクロ一覧を PNG ファイルに描く。
/// KYOTEI_FONT=<日本語フォント> KYOTEI_PREVIEW_DIR=<フォルダ> cargo test -- --ignored preview
#[cfg(test)]
mod pick_dim_tests {
    use super::*;

    #[test]
    fn half_bright_halves_each_channel_and_picks_are_the_top_three_over_the_threshold() {
        assert_eq!(half_bright(0xFFFF), 0x7BEF);
        let mut v = vec![0.01f64; 120];
        v[5] = 0.30;
        v[9] = 0.20;
        v[3] = 0.15;
        v[7] = 0.13;
        v[8] = 0.05;
        let mut p = model::Prediction::default();
        p.p = v;
        assert!(is_pick(&p, 5) && is_pick(&p, 9));
        assert!(!is_pick(&p, 3), "3 番目は厳選に入らない");
        assert!(!is_pick(&p, 8), "12% 未満は厳選に入らない");
    }
}

#[cfg(test)]
mod scratched_before_tests {
    use super::*;

    fn boat(frame: u8, et: Option<f64>) -> before::BoatInfo {
        before::BoatInfo { frame, weight: None, adj_weight: None, et, tilt: None, propeller: None, parts: vec![] }
    }

    #[test]
    fn a_finished_race_gets_the_late_values_for_macros_from_its_pre_race_info() {
        let perms = model::perms();
        let boat = || Some(data::Boat { grade: "B1".into(), nw: 5.0, lw: 5.0, motor2: 35.0, boat2: 30.0, age: 30.0, weight: 52.0, ..Default::default() });
        let race = Race { venue: 3, rno: 9, name: "予選".into(), deadline: "14:30".into(), day: 2, venue_zero: 0.0, boats: vec![boat(), boat(), boat(), boat(), boat(), boat()] };
        let pred = Prediction { p: vec![0.01; 120], top3: [0.5; 6], four: vec![0, 1, 2, 3], line: vec![0, 1, 2, 3, 4, 5], p_line: 0.3, star: 3, ..Default::default() };
        let item = Item { race, pred: Some(pred), grade: "Ippan".into(), avg_st: [0.165; 6], x: Some([[0.0; model::NF]; 6]), late: None, yellow_off: 0 };
        // 結果のファイルの風・波(レースのあと)は 9m・9cm。締切前に公表された直前情報は 4m・6cm
        let mut r = data::RaceResult { wind: Some(9.0), wave: Some(9.0), ..Default::default() };
        r.et = [Some(6.70), Some(6.72), Some(6.71), Some(6.69), Some(6.73), Some(6.74)];
        r.course = [Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)];
        let mut st = Store::default();
        let ymd = "20261217".to_string();
        st.days.insert(ymd.clone(), Day { ymd: ymd.clone(), items: vec![item], results: Some(HashMap::from([((3, 9), r)])), ..Default::default() });
        apply_before_info(&mut st);
        assert!(st.days[&ymd].items[0].late.is_none(), "直前情報が表にないうちは、作らない");
        st.pv.insert("20261217-3-9".into(), data::PreView { wind: Some(4.0), wave: Some(6.0), course: [1, 2, 3, 4, 5, 6], ..Default::default() });
        apply_before_info(&mut st);
        let it = &st.days[&ymd].items[0];
        let l = it.late.as_ref().expect("表の直前情報と結果の展示タイムから作られる");
        assert_eq!((l.wind, l.wave, l.changed), (Some(4.0), Some(6.0), false));
        assert!(l.pred.is_some(), "直前の予想の★をマクロで使える");
        let v = macros::RaceView { race: &it.race, pred: it.pred.as_ref(), grade: &it.grade, perms: &perms, late: it.late.as_ref() };
        let c = |f, op, value| macros::Cond { field: f, op, value, or: false, open: 0, close: 0 };
        assert!(v.matches_cond(&c(macros::Field::DStar, macros::Op::Ge, 1.0)), "直前の予想の★で選べる");
        assert!(v.matches_cond(&c(macros::Field::Wave, macros::Op::Ge, 5.0)));
    }

    #[test]
    fn stabilizer_races_lose_the_yellow_stars_and_get_them_back() {
        let boat = || Some(data::Boat { grade: "B1".into(), nw: 5.0, ..Default::default() });
        let race = Race { venue: 3, rno: 9, name: "予選".into(), deadline: "14:30".into(), day: 2, venue_zero: 0.0, boats: vec![boat(), boat(), boat(), boat(), boat(), boat()] };
        let pred = Prediction { p: vec![0.01; 120], top3: [0.5; 6], four: vec![0, 1, 2, 3], line: vec![0, 1, 2, 3, 4, 5], p_line: 0.3, star: 5, yellow: 3, ..Default::default() };
        let item = Item { race, pred: Some(pred), grade: "Ippan".into(), avg_st: [0.165; 6], x: None, late: None, yellow_off: 0 };
        let ymd = "20261217".to_string();
        let mut st = Store::default();
        st.days.insert(ymd.clone(), Day { ymd: ymd.clone(), items: vec![item], ..Default::default() });
        let mut info = before::BeforeInfo::default();
        info.weather.stabilizer = true;
        st.before.insert(format!("{ymd}-3-9"), BeforeState { info: Some(info), ..Default::default() });
        apply_before_info(&mut st);
        let p = st.days[&ymd].items[0].pred.as_ref().unwrap();
        assert_eq!((p.yellow, p.star), (0, 5), "安定板のレースは灰色の★(5 区分)");
        // 安定板でなくなったら、黄色の★を戻す
        st.before.get_mut(&format!("{ymd}-3-9")).unwrap().info.as_mut().unwrap().weather.stabilizer = false;
        apply_before_info(&mut st);
        assert_eq!(st.days[&ymd].items[0].pred.as_ref().unwrap().yellow, 3);
    }

    #[test]
    fn typed_characters_follow_the_caps_state_and_stop_at_the_limit() {
        let mut ti = TextIn { field: 0, text: String::new(), caps: false, sym: 0 };
        for c in ['a', 'b', '1'] {
            text_in_push(&mut ti, c);
        }
        ti.caps = true;
        text_in_push(&mut ti, 'c');
        text_in_push(&mut ti, SYMBOLS[0]);
        text_in_push(&mut ti, '-');
        assert_eq!(ti.text, "ab1C:-");
        ti.text = "x".repeat(TEXT_IN_MAX);
        text_in_push(&mut ti, 'y');
        assert_eq!(ti.text.chars().count(), TEXT_IN_MAX);
        // キーボードにない記号は、記号の表から入れる(トークンや URL に要る記号がそろう)
        for c in [':', '_', '?', '=', '&', '%', '+', '#', '@', '~'] {
            assert!(SYMBOLS.contains(&c), "{c}");
        }
    }

    #[test]
    fn notify_fields_are_read_and_written_by_row() {
        let mut c = notify::Config::default();
        for i in 0..5 {
            set_notify_field(&mut c, i, format!("v{i}"));
        }
        assert_eq!(c.telegram_token, "v0");
        assert_eq!(c.line_user_id, "v3");
        assert_eq!(c.webhook_url, "v4");
        assert_eq!((0..5).map(|i| notify_field(&c, i).to_string()).collect::<Vec<_>>(), ["v0", "v1", "v2", "v3", "v4"]);
        assert_eq!(notify_value(&c, 0), notify::masked("v0"));
    }

    #[test]
    fn the_alert_body_has_deadline_stars_four_boats_and_the_main_line() {
        let perms = model::perms();
        let boat = || Some(data::Boat { grade: "B1".into(), nw: 5.0, ..Default::default() });
        let race = Race { venue: 3, rno: 9, name: "予選".into(), deadline: "14:30".into(), day: 2, venue_zero: 0.0, boats: vec![boat(), boat(), boat(), boat(), boat(), boat()] };
        let mut pred = Prediction { p: vec![0.01; 120], top3: [0.5; 6], four: vec![0, 1, 2, 3], line: vec![0, 1, 2, 3, 4, 5], p_line: 0.3, star: 4, ..Default::default() };
        let item = Item { race, pred: Some(pred.clone()), grade: "Ippan".into(), avg_st: [0.165; 6], x: None, late: None, yellow_off: 0 };
        let b = alert_body(&item, Some(&pred), &perms, None, false);
        assert!(b.starts_with("締切 14:30\n★4\n4艇 1234\n本線 "), "{b}");
        pred.yellow = 2;
        let b = alert_body(&item, Some(&pred), &perms, Some("A1in1"), true);
        assert!(b.contains("マクロ「A1in1」に当てはまりました") && b.contains("黄色の★2") && !b.contains("★4"), "{b}");
        assert!(alert_body(&item, None, &perms, None, false).contains("予想なし"));
        // 厳選: 12% 以上の買い目を確率の高い順に最大 2 点。なければ「厳選なし」
        assert!(b.contains("厳選なし(12%以上の買い目なし)"), "{b}");
        pred.p[5] = 0.20;
        pred.p[9] = 0.14;
        pred.p[7] = 0.13;
        let b = alert_body(&item, Some(&pred), &perms, None, false);
        let want = format!("厳選 {} 20% {} 14%(過去1年の回収率 約{}%)", combo_text(&perms, 5), combo_text(&perms, 9), SELECT_ROI_PRE);
        assert!(b.ends_with(&want), "{b}");
        assert!(alert_body(&item, Some(&pred), &perms, None, true).contains(&format!("約{}%", SELECT_ROI_DIRECT)));
    }

    /// 画面の状態だけの App(試験用)。
    fn bare_app() -> App {
        App {
            screen: Screen::Macro, back: Screen::Races, overlay_back: Screen::Venues, day_ofs: 0, venue_sel: 0, race_sel: 0, frozen_from: None, scroll: 0, detail_page: 0,
            marks: HashSet::new(), alerted: HashSet::new(), auto_try: HashMap::new(), odds_try: HashMap::new(), jump_to: None, auto_hour: std::collections::VecDeque::new(), banner: None, before_race: None, sim: None, before_goto_sim: false, sim_refetch: None, muted: false, vol: 1, status: Status::default(), help_page: 0,
            scratched: HashMap::new(), by_time: false, upcoming: false, only_b1: false, settings_sel: 0, about_page: 0, notifier: None, ncfg: notify::Config::default(), notify_sel: 0, text_in: None, banner_origin: None, banner_seen: None, banner_hold: false,
            mac: macros::Macro::default(), mac_stem: None, mac_on: false, mac_sel: 0, mac_part: 0, mac_scroll: 0, only_mac: false, input: None,
            name_in: None, anthy: None, load_names: vec![], load_sel: 0, del_armed: None, game: start_game::Game::default(), quiz: quiz::Quiz::default(), game_sel: 0, quiz_drop: false,
        }
    }

    #[test]
    fn naming_a_macro_saves_it_and_renaming_a_saved_one_overwrites_its_file() {
        let _g = macros::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("km-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        let mut app = bare_app();
        app.mac = macros::Macro { name: "新しい".into(), conds: vec![macros::Cond::new(macros::Field::Star)], actions: macros::Actions::default() };
        save_macro(&mut app);
        let first = app.mac_stem.clone().expect("名前を決めると保存される");
        assert!(macros::exists(&first));
        assert_eq!(macros::load(&first).unwrap().name, "新しい");
        // 保存したマクロの名前を変えて決めると、同じファイルに上書きする(増えない)
        let before = macros::list().len();
        app.mac.name = "変えた名前".into();
        save_macro(&mut app);
        assert_eq!(app.mac_stem.as_deref(), Some(first.as_str()));
        assert_eq!(macros::load(&first).unwrap().name, "変えた名前");
        assert_eq!(macros::list().len(), before);
        assert!(app.banner.as_ref().is_some_and(|(m, _)| m.contains("変えた名前")), "保存したことが画面に出る");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_page_without_exhibition_times_is_fetched_again_automatically() {
        let perms = model::perms();
        let (today, sod) = jst_now();
        let d = sod / 60 + 10;
        let race = Race { venue: 3, rno: 1, name: "予選".into(), deadline: format!("{}:{:02}", d / 60, d % 60), day: 2, venue_zero: 0.0, boats: vec![Some(data::Boat::default()); 6] };
        let pred = Prediction { p: vec![0.01; 120], yellow: 5, ..Default::default() };
        let late = |done: bool, yellow: Option<u8>| macros::Late {
            done,
            et: [done.then_some(6.7); 6],
            wind: None,
            wave: None,
            stab: false,
            changed: false,
            pred: yellow.map(|y| Prediction { yellow: y, ..pred.clone() }),
            ev: None,
            seq: 1,
        };
        let cond = |field| macros::Cond { field, op: macros::Op::Ge, value: 3.0, or: false, open: 0, close: 0 };
        let mut app = bare_app();
        app.mac = macros::Macro {
            name: "x".into(),
            conds: vec![cond(macros::Field::YellowN), cond(macros::Field::DYellowN)],
            actions: macros::Actions { notify_late: true, ..macros::Actions::default() },
        };
        app.mac_on = true;
        let mut asks = |l: Option<macros::Late>| {
            let item = Item { race: race.clone(), pred: Some(pred.clone()), grade: "Ippan".into(), avg_st: [0.165; 6], x: None, late: l, yellow_off: 0 };
            let mut st = Store::default();
            st.days.insert(today.clone(), Day { ymd: today.clone(), items: vec![item], ..Default::default() });
            app.auto_try.clear();
            app.auto_hour.clear();
            auto_before(&mut app, &st, &perms);
            BEFORE_REQ.lock().unwrap().take().is_some()
        };
        assert!(asks(None), "まだ取っていない");
        assert!(asks(Some(late(false, None))), "展示タイムが空のページだった");
        assert!(!asks(Some(late(true, Some(4)))), "そろった");
        assert!(!asks(Some(late(true, Some(0)))), "そろって、条件に合わない");
    }

    #[test]
    fn macro_alerts_wait_until_the_macro_screen_is_closed() {
        let perms = model::perms();
        let (today, _) = jst_now();
        let boat = || Some(data::Boat { grade: "B1".into(), nw: 5.0, ..Default::default() });
        let race = Race { venue: 9, rno: 12, name: "予選".into(), deadline: "23:59".into(), day: 2, venue_zero: 0.0, boats: vec![boat(), boat(), boat(), boat(), boat(), boat()] };
        let pred = Prediction { p: vec![0.01; 120], top3: [0.5; 6], four: vec![0, 1, 2, 3], line: vec![0, 1, 2, 3, 4, 5], p_line: 0.3, star: 3, ..Default::default() };
        let late = macros::Late { done: false, et: [None; 6], wind: None, wave: None, stab: false, changed: false, pred: Some(pred.clone()), ev: None, seq: 1 };
        let item = Item { race, pred: Some(pred), grade: "Ippan".into(), avg_st: [0.165; 6], x: None, late: Some(late), yellow_off: 0 };
        let mut st = Store::default();
        st.days.insert(today.clone(), Day { ymd: today.clone(), items: vec![item], ..Default::default() });
        let mut app = bare_app();
        // 直前の予想の★が 1 以上のレースに、直前情報で通知するマクロ。マクロの画面で直している途中
        app.mac = macros::Macro {
            name: "x".into(),
            conds: vec![macros::Cond { field: macros::Field::DStar, op: macros::Op::Ge, value: 1.0, or: false, open: 0, close: 0 }],
            actions: macros::Actions { notify_late: true, ..macros::Actions::default() },
        };
        app.mac_on = true;
        app.screen = Screen::Macro;
        check_late_alerts(&mut app, &st, &perms);
        assert!(app.alerted.is_empty() && app.banner.is_none(), "直している間は通知しない");
        // 画面を出たら、いまの条件で通知する
        app.screen = Screen::Races;
        check_late_alerts(&mut app, &st, &perms);
        assert_eq!(app.alerted.len(), 1);
        assert!(app.banner.is_some());
    }

    #[test]
    fn a_note_from_the_macro_screen_goes_when_the_screen_changes_but_an_alert_stays() {
        let mut app = bare_app();
        // マクロの画面で保存した知らせ
        app.banner = Some(("SDに保存しました: x".into(), Instant::now()));
        settle_banner(&mut app, Screen::Macro, true);
        assert!(app.banner.is_some());
        // 同じ種類の画面(マクロの一覧)に移っても、残る
        app.screen = Screen::MacroLoad;
        settle_banner(&mut app, Screen::Macro, true);
        assert!(app.banner.is_some());
        // Esc で一覧に出たら消える
        app.screen = Screen::Races;
        settle_banner(&mut app, Screen::MacroLoad, true);
        assert!(app.banner.is_none());
        // 締切の通知(キー操作で出たのでない知らせ)は、画面が変わっても残る
        std::thread::sleep(std::time::Duration::from_millis(2));
        app.banner = Some(("5分前 戸田 9R".into(), Instant::now()));
        settle_banner(&mut app, Screen::Macro, false);
        app.screen = Screen::Venues;
        settle_banner(&mut app, Screen::Races, false);
        assert!(app.banner.is_some());
    }

    #[test]
    fn help_and_settings_return_to_where_they_were_opened_and_keep_the_macro_parent() {
        let mut app = bare_app();
        // マクロの画面から P(設定)を開いて Esc で戻っても、マクロの画面の Esc は一覧へ戻れる
        remember_overlay_origin(&mut app, Screen::Macro);
        assert_eq!((app.overlay_back, app.back), (Screen::Macro, Screen::Races));
        // 設定からさらに説明を開いても、戻る先は変わらない
        remember_overlay_origin(&mut app, Screen::Settings);
        assert_eq!(app.overlay_back, Screen::Macro);
        remember_overlay_origin(&mut app, Screen::Detail);
        assert_eq!(app.overlay_back, Screen::Detail);
    }

    #[test]
    fn the_result_line_carries_the_picks() {
        let perms = model::perms();
        let boat = || Some(data::Boat { grade: "B1".into(), nw: 5.0, ..Default::default() });
        let race = Race { venue: 3, rno: 9, name: "予選".into(), deadline: "14:30".into(), day: 2, venue_zero: 0.0, boats: vec![boat(), boat(), boat(), boat(), boat(), boat()] };
        let mut p = vec![0.001; 120];
        p[0] = 0.30; // 1-2-3
        p[1] = 0.15; // 1-2-4
        let pred = Prediction { p, top3: [0.5; 6], four: vec![0, 1, 2, 3], line: vec![0, 1, 2, 3, 4, 5], p_line: 0.5, star: 3, ..Default::default() };
        let item = Item { race, pred: Some(pred), grade: "Ippan".into(), avg_st: [0.165; 6], x: None, late: None, yellow_off: 0 };
        let r = data::RaceResult { combo: Some([0, 1, 2]), yen: 500, ..Default::default() };
        let mut day = Day { ymd: "20261217".into(), items: vec![item], results: Some(HashMap::from([((3, 9), r)])), ..Default::default() };
        let tl = tally(&day, &perms, None);
        assert_eq!((tl.pick_races, tl.pick_hits, tl.pick_tickets), (1, 1, 2));
        assert!(tl.line().ends_with("厳選 的中1/1 回収250%"), "{}", tl.line());
        // 厳選のないレースだけなら、「厳選 該当なし」と出す(黄色の★の一覧は、厳選のあるレースが少ない)
        day.items[0].pred.as_mut().unwrap().p = vec![0.001; 120];
        assert!(tally(&day, &perms, None).line().ends_with("厳選 該当なし"));
    }

    #[test]
    fn a_macro_with_direct_info_is_tallied_by_the_direct_prediction() {
        let perms = model::perms();
        let boat = || Some(data::Boat { grade: "B1".into(), nw: 5.0, ..Default::default() });
        let race = Race { venue: 3, rno: 9, name: "予選".into(), deadline: "14:30".into(), day: 2, venue_zero: 0.0, boats: vec![boat(), boat(), boat(), boat(), boat(), boat()] };
        let mk = |hot: usize| {
            let mut p = vec![0.001; 120];
            p[hot] = 0.30;
            Prediction { p, top3: [0.5; 6], four: vec![0, 1, 2, 3], line: vec![hot], p_line: 0.5, star: 3, ..Default::default() }
        };
        // 前日の予想は 1-2-4、直前の予想は 1-2-3。結果は 1-2-3
        let late = macros::Late { done: false, et: [None; 6], wind: None, wave: None, stab: false, changed: false, pred: Some(mk(0)), ev: None, seq: 0 };
        let item = Item { race, pred: Some(mk(1)), grade: "Ippan".into(), avg_st: [0.165; 6], x: None, late: Some(late), yellow_off: 0 };
        let r = data::RaceResult { combo: Some([0, 1, 2]), yen: 500, ..Default::default() };
        let day = Day { ymd: "20261217".into(), items: vec![item], results: Some(HashMap::from([((3, 9), r)])), ..Default::default() };
        let its: Vec<&Item> = day.items.iter().collect();
        assert_eq!(tally_items(&day, &perms, &its, false).pick_hits, 0);
        assert_eq!(tally_items(&day, &perms, &its, true).pick_hits, 1);
    }

    #[test]
    fn a_finished_race_gives_direct_info_from_the_published_pre_race_info() {
        // 結果のファイルの進入・風・波(レースのあとの値)は使わない
        let mut r = data::RaceResult { wind: Some(7.0), wave: Some(9.0), ..Default::default() };
        // 5 号艇が欠場。スタート展示の進入は 1,2,4,3,(なし),5。本番は 1,2,3,4,(なし),5 だった
        r.et = [Some(6.90), Some(6.92), Some(6.92), Some(6.86), None, Some(6.95)];
        r.course = [Some(1), Some(2), Some(3), Some(4), None, Some(5)];
        let pv = data::PreView { wind: Some(3.0), wave: Some(2.0), course: [1, 2, 4, 3, 0, 5], ..Default::default() };
        assert!(direct_from_result(&r, None).is_none(), "直前情報が表にないレースは、作らない");
        let d = direct_from_result(&r, Some(&pv)).expect("直前情報が作れる");
        assert_eq!((d.wind, d.wave, d.missing.clone()), (Some(3.0), Some(2.0), vec![4]));
        assert_eq!(d.course, Some([1, 2, 4, 3, 6, 5]), "スタート展示の進入。欠場の艇には、空いたコースを当てる");
        assert!(direct_complete(&d));
        let perms = sim::perms();
        let p = direct_pred_from(&[[0.0; model::NF]; 6], &d, &perms).expect("直前の予想が出る");
        assert!(perms.iter().enumerate().all(|(i, c)| !c.contains(&4) || p.p[i] == 0.0));
        // 展示タイムが 4 艇以上ない(不成立など)レースは、作らない
        assert!(direct_from_result(&data::RaceResult::default(), Some(&pv)).is_none());
    }

    #[test]
    fn a_page_with_a_scratched_boat_is_complete_and_gives_a_prediction_without_that_boat() {
        // 5 号艇が欠場: ページには 5 艇しかない
        let boats: Vec<before::BoatInfo> = [1u8, 2, 3, 4, 6].iter().map(|&f| boat(f, Some(6.7 + f as f64 * 0.01))).collect();
        let start_exh: Vec<before::StartExh> = [1u8, 2, 3, 4, 6].iter().enumerate().map(|(i, &f)| before::StartExh { boat: f, course: i as u8 + 1, st: Some(0.15), flag: None }).collect();
        let info = before::BeforeInfo { boats, start_exh, weather: before::Weather { wind: Some(2.0), wave: Some(3.0), ..Default::default() } };
        assert_eq!(info.missing(), vec![4]);
        assert!(info.complete());
        let d = direct_of_info(&info);
        assert!(direct_complete(&d));
        assert_eq!(d.course, Some([1, 2, 3, 4, 6, 5]), "欠場の艇は最後のコースに置く");
        let perms = sim::perms();
        let x = [[0.0; model::NF]; 6];
        let p = direct_pred_from(&x, &d, &perms).expect("欠場があっても直前の予想が出る");
        assert!(perms.iter().enumerate().all(|(i, c)| !c.contains(&4) || p.p[i] == 0.0), "欠場の艇を含む買い目は 0");
        assert!(!p.four.contains(&4) && !p.line.iter().any(|&i| perms[i].contains(&4)));
        assert!((p.p.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        // 展示の前(艇の展示タイムが空)は、欠場があっても、そろっていない
        let mut early = info.clone();
        early.boats[0].et = None;
        assert!(!early.complete());
    }
}

#[cfg(test)]
mod line_order_tests {
    use super::*;

    /// 本線は、画面に出す確率(補正後)の高い順に並ぶ。顔ぶれは変わらない。
    #[test]
    fn the_main_line_is_shown_by_the_calibrated_probability() {
        let mut p = model::Prediction { p: vec![0.0; 120], line: vec![5, 1, 9, 2, 7, 3], ..Default::default() };
        for (i, v) in [(5, 0.140), (1, 0.142), (9, 0.073), (2, 0.059), (7, 0.069), (3, 0.040)] {
            p.p[i] = v;
        }
        let v = line_by_shown_prob(&p);
        assert_eq!(v, vec![1, 5, 9, 7, 2, 3]);
        let mut a = v.clone();
        a.sort();
        let mut b = p.line.clone();
        b.sort();
        assert_eq!(a, b);
    }
}

#[cfg(test)]
mod load_before_tests {
    use super::*;

    /// 起動し直しても、前の日に取った直前情報を読む(前の日のマクロの一覧に、直前の予想の条件で当てはまるレースが出る)。
    #[test]
    fn the_saved_pre_race_info_of_yesterday_is_read_again() {
        let dir = std::env::temp_dir().join(format!("km-before-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let info = before::BeforeInfo::default();
        for key in ["20261219-1-1", "20261220-19-2", "20261221-6-7", "20261221-16-12"] {
            std::fs::write(dir.join(format!("{key}.json")), serde_json::to_vec(&info).unwrap()).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let got = load_before_from(&dir, &[add_days("20261221", -1), "20261221".into()]);
        let mut keys: Vec<&String> = got.keys().collect();
        keys.sort();
        assert_eq!(keys, ["20261220-19-2", "20261221-16-12", "20261221-6-7"]);
        assert!(got.values().all(|b| b.info.is_some() && !b.pending));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod about_info_tests {
    use super::*;

    /// 設定画面の「版・モデル・検証結果」(`model/about.json`)が、いまのビルドと合っているか。
    /// 版やモデルを替えたら、about.json の版と、検証結果の数字(README の検証結果と同じ)を更新する。
    #[test]
    fn about_info_matches_the_build() {
        let a = about();
        assert_eq!(a.app_version, env!("CARGO_PKG_VERSION"), "アプリの版を替えたら、model/about.json も更新する");
        assert_eq!(a.pre_version, model::params().version, "前日の予想のモデルを替えたら、model/about.json の版と検証結果を更新する");
        assert_eq!(a.direct_version, model::params_direct().version, "直前の予想のモデルを替えたら、model/about.json の版と検証結果を更新する");
        assert!(about_page1().iter().all(|l| !l.is_empty()));
        assert_eq!(about_rows().len(), 6);
        assert!(about_rows().iter().all(|(_, v)| v.iter().all(|c| !c.is_empty())));
        assert_eq!((with_commas(55935), with_commas(999), with_commas(1000)), ("55,935".to_string(), "999".to_string(), "1,000".to_string()));
    }
}

#[cfg(test)]
mod day_tests {
    use super::*;

    #[test]
    fn sleep_choices_go_round() {
        assert_eq!(next_sleep(30, 1), 60);
        assert_eq!(next_sleep(120, 1), 0);
        assert_eq!(next_sleep(0, 1), 15);
        assert_eq!(next_sleep(15, -1), 0);
        assert_eq!(next_sleep(77, 1), 60); // 未知の値は既定の 30 として扱う
        assert_eq!(sleep_label(0), "しない");
        assert_eq!(sleep_label(90), "90秒");
    }

    #[test]
    fn long_footer_flows_like_a_ticker() {
        let w = 360.0; // 一周は 360 + 空き 40 = 400 px、45 px/秒
        assert_eq!(ticker_offset(w, 0), 0.0);
        assert!((ticker_offset(w, 1000) - 45.0).abs() < 0.01); // 止まらずに流れる
        assert!((ticker_offset(w, 4000) - 180.0).abs() < 0.01);
        let lap_ms = ((w + TICKER_GAP) / 45.0 * 1000.0) as u128;
        assert!(ticker_offset(w, lap_ms + 1) < 1.0); // 一周で最初に戻る
        assert!(ticker_offset(w, lap_ms - 1) > w + TICKER_GAP - 1.0);
    }

    #[test]
    fn old_cache_files_go_and_the_window_stays() {
        let d = std::env::temp_dir().join(format!("km-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for n in ["b261208.lzh", "b261209.lzh", "b261216.lzh", "d261208.json.gz", "d261215.json.gz", "k261209.lzh", "new.json.gz", "old.json.gz", "b26120.lzh"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        prune_dated(&d, 'b', ".lzh", "20261209"); // 12/09 から先は残す
        prune_dated(&d, 'd', ".json.gz", "20261209");
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        // b261208 と d261208 だけが消える。k(結果)、new/old の表、日の形でないファイルには触らない
        assert_eq!(left, ["b26120.lzh", "b261209.lzh", "b261216.lzh", "d261215.json.gz", "k261209.lzh", "new.json.gz", "old.json.gz"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday("20261215"), "火");
        // 月日は、どの画面でも 0 を付けない
        assert_eq!((month_day("20270102"), month_day("20271010"), month_day("20261231")), ("1/2".into(), "10/10".into(), "12/31".into()));
        assert_eq!(weekday("20240229"), "木");
        assert_eq!(weekday("20000101"), "土");
        let _ = weekday("20261399"); // 不正な月でも panic しない
        assert_eq!(weekday("20261399"), "");
    }

    #[test]
    fn days_go_from_a_week_ago_to_tomorrow() {
        let st = Store::default();
        let mut app = App {
            screen: Screen::Venues, back: Screen::Venues, overlay_back: Screen::Venues, day_ofs: 0, venue_sel: 3, race_sel: 2, frozen_from: None, scroll: 1, detail_page: 0,
            marks: HashSet::new(), alerted: HashSet::new(), auto_try: HashMap::new(), odds_try: HashMap::new(), jump_to: None, auto_hour: std::collections::VecDeque::new(), banner: None, before_race: None, sim: None, before_goto_sim: false, sim_refetch: None, muted: false, vol: 1, status: Status::default(), help_page: 0,
            scratched: HashMap::new(), by_time: false, upcoming: false, only_b1: false, settings_sel: 0, about_page: 0, notifier: None, ncfg: notify::Config::default(), notify_sel: 0, text_in: None, banner_origin: None, banner_seen: None, banner_hold: false,
            mac: macros::Macro::default(), mac_stem: None, mac_on: false, mac_sel: 0, mac_part: 0, mac_scroll: 0, only_mac: false,
            input: None, name_in: None, anthy: None, load_names: vec![], load_sel: 0, del_armed: None, game: start_game::Game::default(), quiz: quiz::Quiz::default(), game_sel: 0, quiz_drop: false,
        };
        for _ in 0..10 {
            let o = app.day_ofs - 1;
            switch_day(&mut app, &st, "20261215", o);
        }
        assert_eq!(app.day_ofs, -PAST_DAYS);
        assert_eq!((app.venue_sel, app.race_sel, app.scroll), (0, 0, 0));
        switch_day(&mut app, &st, "20261215", 5);
        assert_eq!(app.day_ofs, 1);
        switch_day(&mut app, &st, "20261215", 0);
        assert_eq!(app.day_ofs, 0);
    }
}

#[cfg(test)]
mod preview {
    use super::*;

    fn png(fb: &Fb, path: &std::path::Path) {
        use std::io::Write;
        let mut raw = vec![];
        for y in 0..fb.h {
            raw.push(0u8);
            for x in 0..fb.w {
                let p = fb.buf[y * fb.stride + x];
                raw.extend([((p >> 11) & 31) as u8 * 8, ((p >> 5) & 63) as u8 * 4, (p & 31) as u8 * 8]);
            }
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let idat = z.finish().unwrap();
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |k: &[u8; 4], d: &[u8]| {
            out.extend((d.len() as u32).to_be_bytes());
            let mut c = flate2::Crc::new();
            c.update(k);
            c.update(d);
            out.extend(k);
            out.extend(d);
            out.extend(c.sum().to_be_bytes());
        };
        let mut ihdr = vec![];
        ihdr.extend((fb.w as u32).to_be_bytes());
        ihdr.extend((fb.h as u32).to_be_bytes());
        ihdr.extend([8u8, 2, 0, 0, 0]);
        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", &idat);
        chunk(b"IEND", &[]);
        std::fs::write(path, out).unwrap();
    }

    /// 端末の NetworkManager の動きをまねる: 切れた状態では「切断」は失敗し、電波を入れ直すだけではつながらない。
    fn fake_wifi(state: &'static str, fail_connects: u32) -> (bool, Vec<String>) {
        let st = std::cell::Cell::new(state);
        let fails = std::cell::Cell::new(fail_connects);
        let log = std::cell::RefCell::new(Vec::new());
        let run = |a: &[&str]| -> Option<String> {
            if a[0] == "-t" {
                return Some(format!("p2p-dev-wlan0:wifi-p2p:disconnected\nwlan0:wifi:{}\nlo:loopback:connected (externally)\n", st.get()));
            }
            log.borrow_mut().push(a.join(" "));
            match a {
                ["device", "disconnect", _] if st.get() != "connected" => return None,
                ["device", "disconnect", _] => st.set("disconnected"),
                ["radio", "wifi", "off"] => st.set("unavailable"),
                ["radio", "wifi", "on"] => st.set("disconnected"),
                ["-w", _, "device", "connect", _] => {
                    if st.get() == "unavailable" || fails.get() > 0 {
                        fails.set(fails.get().saturating_sub(1));
                        return None;
                    }
                    st.set("connected");
                }
                _ => panic!("{a:?}"),
            }
            Some(String::new())
        };
        let ok = reset_wifi(&run, &|_| {});
        assert_eq!(ok, st.get() == "connected");
        (ok, log.into_inner())
    }

    #[test]
    fn a_disconnected_wifi_is_connected_without_toggling_the_radio() {
        let c = "-w 20 device connect wlan0";
        assert_eq!(fake_wifi("disconnected", 0), (true, vec![c.to_string()]));
        assert_eq!(fake_wifi("connected", 0), (true, vec!["device disconnect wlan0".to_string(), c.to_string()]));
        assert_eq!(fake_wifi("unavailable", 0), (true, vec!["radio wifi on".to_string(), c.to_string()]));
        // 1 回で見つからなければ頼み直し、だめなら電波を入れ直して、もう一度頼む
        assert!(fake_wifi("disconnected", 2).0);
        assert!(fake_wifi("connected", 4).0);
        assert!(!fake_wifi("disconnected", 99).0);
    }

    #[test]
    fn a_disconnected_wifi_does_not_wait_ten_minutes() {
        let s = |n| Some(Duration::from_secs(n));
        assert!(may_reset_wifi(None, true) && may_reset_wifi(None, false));
        assert!(!may_reset_wifi(s(599), true) && may_reset_wifi(s(600), true));
        assert!(!may_reset_wifi(s(29), false) && may_reset_wifi(s(30), false));
    }

    #[test]
    #[ignore = "writes PNG previews: set KYOTEI_FONT and KYOTEI_PREVIEW_DIR"]
    fn preview() {
        let font = std::env::var("KYOTEI_FONT").expect("KYOTEI_FONT");
        let out = std::path::PathBuf::from(std::env::var("KYOTEI_PREVIEW_DIR").expect("KYOTEI_PREVIEW_DIR"));
        let t = Text::load_from(&font).expect("font");
        let mut fb = Fb { file: std::fs::OpenOptions::new().write(true).open("/dev/null").unwrap(), w: 320, h: 170, stride: 320, buf: vec![0; 320 * 170] };
        let perms = model::perms();
        // 1 会場 12 レースの 1 日分、結果つき
        let (today, _) = jst_now();
        let ymd = add_days(&today, -1);
        let mut items = vec![];
        let mut results = HashMap::new();
        for r in 1..=12u32 {
            let boat = |g: &str| Some(data::Boat { grade: g.into(), nw: 6.0, lw: 5.0, motor2: 40.0, boat2: 30.0, age: 30.0, weight: 52.0, ..Default::default() });
            let race = Race { venue: 24, rno: r, name: if r == 12 { "優勝戦".into() } else { "予選".into() }, deadline: format!("{}:{:02}", 10 + r / 2, (r % 2) * 30), day: 3, venue_zero: 0.0,
                boats: vec![boat(if r % 3 == 0 { "B1" } else { "A1" }), boat("B1"), boat("A2"), boat("B1"), boat("B2"), boat("B1")] };
            let p: Vec<f64> = perms.iter().map(|c| if c[0] == 0 { 0.6 / 20.0 } else { 0.4 / 100.0 }).collect();
            let pred = Prediction { p, top3: [0.9, 0.5, 0.5, 0.4, 0.4, 0.3], four: vec![0, 1, 2, 3], line: vec![0, 1, 2, 3, 4, 5], p_line: 0.3, p_box: 0.6, star: (r % 5 + 1) as u8, yellow: (r % 6) as u8, ..Default::default() };
            items.push(Item { race, pred: Some(pred), grade: "G1".into(), avg_st: [0.165; 6], x: None, late: None, yellow_off: 0 });
            results.insert((24, r), data::RaceResult { combo: Some(perms[(r as usize * 7) % 6]), yen: 1230, refund: vec![], void: false, ..Default::default() });
        }
        let mut store = Store::default();
        store.days.insert(ymd.clone(), Day { ymd: ymd.clone(), prog: vec![], table_asof: String::new(), items, results: Some(results) });
        let mut app = App {
            screen: Screen::Macro, back: Screen::Venues, overlay_back: Screen::Macro, day_ofs: -1, venue_sel: 0, race_sel: 0, frozen_from: None, scroll: 0, detail_page: 0,
            marks: HashSet::new(), alerted: HashSet::new(), auto_try: HashMap::new(), odds_try: HashMap::new(), jump_to: None, auto_hour: std::collections::VecDeque::new(), banner: None, before_race: None, sim: None, before_goto_sim: false, sim_refetch: None, muted: false, vol: 1, status: Status::default(), help_page: 6 - 1,
            scratched: HashMap::new(), by_time: false, upcoming: false, only_b1: false, settings_sel: 0, about_page: 0, notifier: None, ncfg: notify::Config::default(), notify_sel: 0, text_in: None, banner_origin: None, banner_seen: None, banner_hold: false,
            mac: macros::Macro { name: "A1in1".into(), conds: vec![
                macros::Cond { field: macros::Field::Star, op: macros::Op::Ge, value: 3.0, or: false, open: 0, close: 0 },
                macros::Cond { field: macros::Field::BoatGrade(0), op: macros::Op::Eq, value: 0.0, or: false, open: 1, close: 0 },
                macros::Cond { field: macros::Field::NatWin(2), op: macros::Op::Le, value: 6.5, or: true, open: 0, close: 1 },
            ], actions: macros::Actions::default() },
            mac_stem: Some("A1in1".into()), mac_on: true, mac_sel: 1, mac_part: 2, mac_scroll: 0, only_mac: false, input: None,
            name_in: None, anthy: None,
            load_names: vec![("A1in1".into(), "A1in1".into()), ("m1a2b3c4d".into(), "本命狙い".into())], load_sel: 1,
            del_armed: None, game: start_game::Game::default(), quiz: quiz::Quiz::default(), game_sel: 0, quiz_drop: false,
        };
        let pr = model::params();
        std::fs::create_dir_all(&out).unwrap();
        for (name, screen) in [("macro", Screen::Macro), ("macro_load", Screen::MacroLoad), ("macro_share", Screen::MacroShare), ("help_macro", Screen::Help)] {
            app.screen = screen;
            draw(&mut fb, &t, &mut app, &store, &pr, &perms);
            png(&fb, &out.join(format!("{name}.png")));
        }
        app.input = Some((Input::Code, "KM1-0G1".into()));
        app.screen = Screen::Macro;
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("macro_input.png"));
        app.input = None;
        // 名前の入力: かなを打っている所と、変換している所
        let mut ni = name_input::NameInput::new("1号艇");
        for c in "honmei".chars() {
            ni.key(name_input::Key::Char(c), &mut app.anthy);
        }
        app.name_in = Some(ni);
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("macro_name_kana.png"));
        if let Some(ni) = app.name_in.as_mut() {
            ni.key(name_input::Key::Space, &mut app.anthy);
        }
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("macro_name_conv.png"));
        app.name_in = None;
        app.ncfg = notify::Config { telegram_token: "123456789:AAEhBP0av28Qq9kXyZ".into(), telegram_chat_id: "12345678".into(), webhook_url: "https://hooks.slack.com/services/T000/B000/xxxx".into(), ..Default::default() };
        for sel in 0..4 {
            app.screen = Screen::Settings;
            app.settings_sel = sel;
            draw(&mut fb, &t, &mut app, &store, &pr, &perms);
            png(&fb, &out.join(format!("settings_{sel}.png")));
        }
        app.screen = Screen::Notify;
        app.notify_sel = 0;
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("notify_list.png"));
        app.text_in = Some(TextIn { field: 2, text: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEYwJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(), caps: true, sym: 3 });
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("notify_input.png"));
        app.text_in = None;
        app.screen = Screen::Races;
        app.by_time = false;
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("races_marked.png"));
        app.by_time = true;
        app.only_mac = true;
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("races_macro_only.png"));
        // 今日の開催場、レース一覧、詳細(締切までの残りがいろいろな場)
        let sod = jst_now().1;
        let mut live = store.days[&ymd].items.clone();
        for (i, it) in live.iter_mut().enumerate() {
            let at = sod + [60, 200, 600, 1500, 3000, 5000, 9000, 9000, 9000, -600, 7000, 8000][i];
            it.race.venue = [3, 24, 12, 4, 5, 8, 10, 11, 13, 17, 24, 24][i];
            it.race.deadline = format!("{:02}:{:02}", at / 3600, at / 60 % 60);
        }
        store.days.insert(today.clone(), Day { ymd: today.clone(), prog: vec![], table_asof: String::new(), items: live, results: None });
        (app.day_ofs, app.only_mac, app.mac_on, app.scroll) = (0, false, false, 0);
        for (name, screen, by_time, sel) in [("night_venues", Screen::Venues, false, 2), ("night_races", Screen::Races, true, 3), ("night_detail", Screen::Detail, true, 3)] {
            (app.screen, app.by_time, app.venue_sel, app.race_sel) = (screen, by_time, sel, sel);
            draw(&mut fb, &t, &mut app, &store, &pr, &perms);
            png(&fb, &out.join(format!("{name}.png")));
        }
        for (page, name) in [(1, "night_box"), (2, "night_racers")] {
            app.detail_page = page;
            draw(&mut fb, &t, &mut app, &store, &pr, &perms);
            png(&fb, &out.join(format!("{name}.png")));
        }
        app.detail_page = 0;
        // 直前情報、展開ボードの「もし」と「事故」、アプリについて
        let key = format!("{today}-3-1");
        let info = before::BeforeInfo {
            boats: (1..=6u8).map(|k| before::BoatInfo { frame: k, weight: Some(52.0), et: Some(6.7 + k as f64 / 100.0), tilt: Some(-0.5), parts: if k == 3 { vec!["リング×2".into(), "電気".into()] } else { vec![] }, ..Default::default() }).collect(),
            start_exh: (1..=6u8).map(|k| before::StartExh { boat: k, course: if k == 5 { 6 } else if k == 6 { 5 } else { k }, st: Some(if k == 2 { -0.03 } else { 0.12 }), flag: (k == 2).then_some('F') }).collect(),
            weather: before::Weather { weather: Some("晴".into()), wind: Some(3.0), wave: Some(2.0), air_temp: Some(9.0), ..Default::default() },
        };
        store.before.insert(key, BeforeState { info: Some(info), at: Some(Instant::now()), ..Default::default() });
        app.before_race = Some((today.clone(), 3, 1, "江戸川".into()));
        app.screen = Screen::Before;
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("night_before.png"));
        app.screen = Screen::Sim;
        let mut cx = sim_ctx_for(&store.days[&today].items[0], &today).unwrap();
        for stage in [0, 1, 3, STAGE_IF, STAGE_RISK] {
            (cx.sess.stage, cx.from_stage) = (stage, stage);
            app.sim = Some(cx);
            draw(&mut fb, &t, &mut app, &store, &pr, &perms);
            png(&fb, &out.join(format!("night_sim{stage}.png")));
            cx = app.sim.take().unwrap();
        }
        app.screen = Screen::About;
        for page in 0..ABOUT_PAGES {
            app.about_page = page;
            draw(&mut fb, &t, &mut app, &store, &pr, &perms);
            png(&fb, &out.join(format!("night_about{page}.png")));
        }
        for (i, secs) in [0.3, 0.6, 0.9, 1.2, 1.5, 1.9, 2.8, 3.7].iter().enumerate() {
            title::draw(&mut fb, &t, *secs, *secs);
            png(&fb, &out.join(format!("title{i}.png")));
        }
        // 番組表と直前情報を待っている間
        (app.day_ofs, app.screen) = (-3, Screen::Venues);
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        for (i, secs) in [0.3, 0.9, 1.5, 2.1].iter().enumerate() {
            theme::night(&mut fb);
            theme::waiting(&mut fb, &t, "番組表を待っています", *secs);
            png(&fb, &out.join(format!("night_wait{i}.png")));
        }
        (app.day_ofs, app.by_time) = (-1, true);
        app.screen = Screen::Races;
        draw(&mut fb, &t, &mut app, &store, &pr, &perms);
        png(&fb, &out.join("night_races_past.png"));
        // 展開ボードの場面。a は標準のまま、b は 4 号艇が早いスタート
        app.screen = Screen::Sim;
        for (case, st) in [("a", [0.16; 6]), ("b", [0.19, 0.20, 0.18, 0.08, 0.15, 0.17])] {
            let mut it = store.days[&ymd].items[0].clone();
            it.avg_st = st;
            let mut cx = sim_ctx_for(&it, &ymd).unwrap();
            for stage in 0..4 {
                (cx.sess.stage, cx.from_stage, cx.sess.sel) = (stage, stage, 2);
                app.sim = Some(cx);
                draw(&mut fb, &t, &mut app, &store, &pr, &perms);
                std::fs::write(out.join(format!("sim_{case}{stage}.raw")), fb.buf.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
                cx = app.sim.take().unwrap();
            }
        }
    }
}
