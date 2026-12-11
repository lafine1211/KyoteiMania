//! KyoteiMania: previous-day trifecta prediction for CardputerZero.
//!
//! Every device downloads the official program (B) and period-stat (fan) files itself and computes the
//! prediction locally; nothing official is redistributed. No betting function.

mod data;
mod model;
mod ui;

use data::{Race, Racer};
use model::{Params, Prediction};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ui::*;

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

// ---------- day data ----------

#[derive(Clone)]
struct Item {
    race: Race,
    pred: Option<Prediction>,
}

#[derive(Default)]
#[allow(dead_code)]
struct Day {
    ymd: String,
    prog: Vec<u8>,      // program file, kept to rebuild when a newer table arrives
    table_asof: String, // table used for the predictions ("" = none)
    items: Vec<Item>,
    results: Option<HashMap<(u32, u32), data::RaceResult>>,
}

#[derive(Default)]
struct Store {
    days: HashMap<String, Day>,
    message: String,
    tries: HashMap<String, (u32, Option<Instant>)>, // ymd -> (failures today, last try)
}

fn fan_cache_dir() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    std::path::PathBuf::from(home).join(".local/share/kyoteimania")
}

/// Period stats: SD cache (written once per period), else download and keep.
fn load_fan(name: &str) -> Result<HashMap<u32, Racer>, String> {
    let dir = fan_cache_dir();
    let path = dir.join(format!("{name}.lzh"));
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            let b = data::fetch(&data::fan_url(name))?;
            data::unlzh(&b)?; // check before keeping it
            let _ = std::fs::create_dir_all(&dir);
            // remove older periods: only the file in force is kept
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
        .map(|race| {
            let pred = model::features(&race, fan, ymd, table).map(|x| model::predict(pr, perms, &x));
            Item { race, pred }
        })
        .collect();
    let table_asof = table.map(|t| t.asof.clone()).unwrap_or_default();
    Ok(Day { ymd: ymd.to_string(), prog: prog_lzh.to_vec(), table_asof, items, results: None })
}

/// Grades and racer x venue counts: the newest two tables, kept on the SD card (one write per day).
struct Tables {
    list: Vec<data::Table>, // newest first
}

impl Tables {
    fn dir() -> std::path::PathBuf {
        fan_cache_dir().join("table")
    }
    fn load() -> Tables {
        let mut list: Vec<data::Table> = ["new.json.gz", "old.json.gz"]
            .iter()
            .filter_map(|f| std::fs::read(Self::dir().join(f)).ok())
            .filter_map(|b| data::parse_table(&b).ok())
            .collect();
        list.sort_by(|a, b| b.asof.cmp(&a.asof));
        Tables { list }
    }
    fn newest(&self) -> &str {
        self.list.first().map(|t| t.asof.as_str()).unwrap_or("")
    }
    /// The newest table with only results from before `ymd`.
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
        Ok(true)
    }
}

fn add_days(ymd: &str, n: i64) -> String {
    // via JST epoch arithmetic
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

/// Background loader: today's program at start and after the date changes; tomorrow's after 17:00.
/// A failed download waits 30 minutes; at most 3 tries per file per day. `refresh` retries now.
fn loader(store: Arc<Mutex<Store>>, refresh: Arc<AtomicBool>) {
    let pr = model::params();
    let perms = model::perms();
    let mut fans: HashMap<String, HashMap<u32, Racer>> = HashMap::new();
    let mut tables = Tables::load();
    let mut table_try: (String, u32, Option<Instant>) = (String::new(), 0, None); // day, tries, last
    loop {
        if STOP.load(Ordering::SeqCst) {
            return;
        }
        let manual = refresh.swap(false, Ordering::SeqCst);
        let (today, sod) = jst_now();
        let yesterday = add_days(&today, -1);
        // table: wanted when it does not count yesterday yet; 30 minutes apart, 6 tries a day
        if table_try.0 != today {
            table_try = (today.clone(), 0, None);
        }
        if tables.newest() < yesterday.as_str()
            && (manual || (table_try.1 < 6 && table_try.2.map(|t| t.elapsed() >= Duration::from_secs(1800)).unwrap_or(true)))
        {
            let got = data::fetch(data::TABLE_URL).and_then(|b| tables.add(&b));
            if !matches!(got, Ok(true)) {
                table_try.1 += 1;
                table_try.2 = Some(Instant::now());
            }
            // rebuild days whose predictions used an older table than the one now in force
            let stale: Vec<(String, Vec<u8>)> = {
                let st = store.lock().unwrap();
                st.days
                    .values()
                    .filter(|d| tables.pick(&d.ymd).map(|t| t.asof.as_str()).unwrap_or("") != d.table_asof)
                    .map(|d| (d.ymd.clone(), d.prog.clone()))
                    .collect()
            };
            for (ymd, prog) in stale {
                let fname = data::fan_for(&ymd);
                if let Some(fan) = fans.get(&fname) {
                    if let Ok(mut day) = build_day(&ymd, &prog, fan, tables.pick(&ymd), &pr, &perms) {
                        let mut st = store.lock().unwrap();
                        if let Some(old) = st.days.get_mut(&ymd) {
                            day.results = old.results.take();
                            *old = day;
                        }
                    }
                }
            }
        }
        let mut want = vec![today.clone(), yesterday.clone()];
        if sod >= 17 * 3600 {
            want.push(add_days(&today, 1));
        }
        for ymd in want {
            let due = {
                let mut st = store.lock().unwrap();
                st.days.retain(|k, _| *k >= yesterday);
                if st.days.contains_key(&ymd) {
                    false
                } else {
                    let (n, last) = st.tries.get(&ymd).cloned().unwrap_or((0, None));
                    manual || (n < 3 && last.map(|t| t.elapsed() >= Duration::from_secs(1800)).unwrap_or(true))
                }
            };
            if !due {
                continue;
            }
            if ymd == today {
                store.lock().unwrap().message = format!("{}/{} の番組表を取得中", &ymd[4..6], &ymd[6..]);
            }
            let fname = data::fan_for(&ymd);
            let res = (|| -> Result<Day, String> {
                if !fans.contains_key(&fname) {
                    fans.insert(fname.clone(), load_fan(&fname)?);
                }
                let b = data::fetch(&data::program_url(&ymd))?;
                build_day(&ymd, &b, &fans[&fname], tables.pick(&ymd), &pr, &perms)
            })();
            let mut st = store.lock().unwrap();
            match res {
                Ok(day) => {
                    st.message.clear();
                    st.days.insert(ymd.clone(), day);
                }
                Err(e) => {
                    let ent = st.tries.entry(ymd.clone()).or_insert((0, None));
                    ent.0 += 1;
                    ent.1 = Some(Instant::now());
                    st.message = if ymd == today { if e.is_ascii() { format!("取得できません: {}", e.chars().take(30).collect::<String>()) } else { e.chars().take(30).collect::<String>() } } else { String::new() };
                }
            }
        }
        // results (K): yesterday's, and today's after 21:30
        let mut rwant = vec![yesterday.clone()];
        if sod >= 21 * 3600 + 1800 {
            rwant.push(today.clone());
        }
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
            let res = data::fetch(&data::results_url(&ymd))
                .and_then(|b| data::unlzh(&b))
                .map(|raw| data::parse_results(&data::sjis(&raw)));
            let mut st = store.lock().unwrap();
            match res {
                Ok(r) if !r.is_empty() => {
                    if let Some(d) = st.days.get_mut(&ymd) {
                        d.results = Some(r);
                    }
                }
                _ => {
                    let ent = st.tries.entry(key).or_insert((0, None));
                    ent.0 += 1;
                    ent.1 = Some(Instant::now());
                }
            }
        }
        for _ in 0..50 {
            if refresh.load(Ordering::SeqCst) || STOP.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

// ---------- screens ----------

#[derive(PartialEq, Clone, Copy)]
enum Screen {
    Venues,
    Races,
    Detail,
    Help,
}

struct App {
    screen: Screen,
    back: Screen,
    day_ofs: i64, // -1 yesterday, 0 today, 1 tomorrow
    venue_sel: usize,
    race_sel: usize,
    scroll: usize,
    show_box: bool,
    marks: HashSet<String>,
    alerted: HashSet<(String, u8)>,
    banner: Option<(String, Instant)>,
    muted: bool,
    vol: usize,
    status: Status,
    help_page: usize,
    scratched: HashMap<String, Vec<usize>>,
}

const VOLUMES: [f32; 3] = [0.3, 0.6, 1.0];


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

fn header(fb: &mut Fb, t: &Text, app: &App, title: &str) {
    let (_, sod) = jst_now();
    fb.rect(0, 0, fb.w as i32, 16, rgb(20, 20, 30));
    t.draw(fb, 2.0, 0.0, &format!("{:02}:{:02}", sod / 3600, sod / 60 % 60), 13.0, FG);
    t.draw(fb, 42.0, 0.0, title, 13.0, FG);
    let x = draw_status(fb, t, &app.status);
    let snd = if app.muted { "音×".to_string() } else { format!("音{}", app.vol + 1) };
    t.draw_right(fb, x - 6.0, 1.0, &snd, 12.0, DIM);
}

/// 画面下の操作の案内。13 px で描き、幅に収まらない長さのときだけ縮める。
fn footer(fb: &mut Fb, t: &Text, s: &str) {
    let avail = fb.w as f32 - 4.0;
    let mut size = 13.0_f32;
    let w = t.width(s, size);
    if w > avail {
        size = (size * avail / w).max(9.0);
    }
    t.draw(fb, 2.0, fb.h as f32 - (size + 3.0), s, size, FOOT);
}

fn star_stat<'a>(pr: &'a Params, star: u8) -> Option<&'a model::StarStat> {
    pr.stars.get("train").and_then(|m| m.get(&star.to_string()))
}

fn draw(fb: &mut Fb, t: &Text, app: &mut App, store: &Store, pr: &Params, perms: &[[usize; 3]]) {
    fb.clear(BG);
    let (today, sod) = jst_now();
    let ymd = add_days(&today, app.day_ofs);
    let dname = match app.day_ofs {
        -1 => "昨日 ",
        0 => "今日 ",
        _ => "明日 ",
    };
    let dlabel = format!("{}{}/{}", dname, ymd[4..6].trim_start_matches('0'), &ymd[6..]);
    if app.screen == Screen::Help {
        draw_help(fb, t, app, pr);
        return;
    }
    let Some(day) = store.days.get(&ymd) else {
        header(fb, t, app, &format!("KyoteiMania {dlabel}"));
        let msg = if !store.message.is_empty() {
            store.message.clone()
        } else if app.day_ofs == 1 {
            "明日の番組表はまだ出ていません".to_string()
        } else if app.day_ofs == -1 {
            "昨日の番組表を取得中".to_string()
        } else {
            "番組表を待っています".to_string()
        };
        t.draw(fb, 8.0, 60.0, &msg, 14.0, FG);
        footer(fb, t, "T 今日/明日  R 取り直し  H 説明  Q 終了");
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
                    fb.rect(0, y, fb.w as i32, ROW, SEL);
                }
                let its: Vec<&Item> = day.items.iter().filter(|it| it.race.venue == *v).collect();
                let next = its.iter().find(|it| app.day_ofs != 0 || deadline_sec(&it.race).map(|d| d - sod > -60).unwrap_or(false));
                let n5 = its.iter().filter(|it| it.pred.as_ref().map(|p| p.star == 5).unwrap_or(false)).count();
                let yf = y as f32;
                t.draw(fb, 4.0, yf, data::VENUES[(*v as usize).saturating_sub(1).min(23)], 13.0, FG);
                let vt = day.results.as_ref().map(|_| tally(day, perms, Some(*v)));
                match (vt, next) {
                    (Some(tl), _) if tl.races > 0 => {
                        t.draw(fb, 70.0, yf, &format!("本線 的中 {}/{}", tl.line_hits, tl.races), 13.0, FG);
                    }
                    (_, Some(it)) => {
                        t.draw(fb, 70.0, yf, &format!("次 {}R {}", it.race.rno, it.race.deadline), 13.0, FG);
                    }
                    _ => {
                        t.draw(fb, 70.0, yf, "終了", 13.0, DIM);
                    }
                }
                let s5 = format!("★×{n5}"); // number of ★5 races at this venue
                t.draw(fb, 180.0, yf, &s5, 13.0, if n5 > 0 { STAR } else { DIM });
                let marked = its.iter().filter(|it| app.marks.contains(&race_key(&ymd, &it.race))).count();
                if marked > 0 {
                    t.draw_right(fb, fb.w as f32 - 4.0, yf, &format!("印{marked}"), 13.0, HI);
                }
            }
            match day.results.as_ref().map(|_| tally(day, perms, None)) {
                Some(tl) if tl.races > 0 => {
                    let line = format!(
                        "本線 的中{}/{} 回収{:.0}%  ボックス 的中{}/{} 回収{:.0}%",
                        tl.line_hits, tl.races, tl.line_ret / (6.0 * tl.races as f64) * 100.0,
                        tl.box_hits, tl.races, tl.box_ret / (24.0 * tl.races as f64) * 100.0
                    );
                    footer(fb, t, &line);
                }
                _ => footer(fb, t, "F↑X↓ Enter選択 T日の切替 H説明 M音 Q終了"),
            }
        }
        Screen::Races | Screen::Detail => {
            let v = vs[app.venue_sel];
            let its: Vec<&Item> = day.items.iter().filter(|it| it.race.venue == v).collect();
            app.race_sel = app.race_sel.min(its.len().saturating_sub(1));
            let vname = data::VENUES[(v as usize).saturating_sub(1).min(23)];
            if app.screen == Screen::Races {
                header(fb, t, app, &format!("{vname} {dlabel}"));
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
                        fb.rect(0, y, fb.w as i32, ROW, SEL);
                    }
                    let yf = y as f32;
                    t.draw_right(fb, 26.0, yf, &format!("{}R", it.race.rno), 13.0, FG);
                    t.draw(fb, 32.0, yf, &it.race.deadline, 13.0, FG);
                    match &it.pred {
                        Some(p) => {
                            t.draw(fb, 72.0, yf, &stars(p.star), 12.0, if p.b1 { HI } else { STAR });
                            for (k, &b) in p.four.iter().enumerate() {
                                boat_badge(fb, t, 140 + k as i32 * 16, y + 2, b as u32 + 1, 13);
                            }
                        }
                        None => {
                            t.draw(fb, 72.0, yf, "予想なし", 12.0, DIM);
                        }
                    }
                    if app.marks.contains(&race_key(&ymd, &it.race)) {
                        t.draw(fb, 210.0, yf, "印", 13.0, HI);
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
                footer(fb, t, "F↑X↓ Enter詳細 S印(締切の知らせ) T日の切替 Esc戻る");
            } else if let Some(it) = its.get(app.race_sel) {
                let res = day.results.as_ref().and_then(|m| m.get(&(it.race.venue, it.race.rno)));
                draw_detail(fb, t, app, &ymd, it, res, sod, pr, perms, vname);
            }
        }
        Screen::Help => {}
    }
    if let Some((msg, at)) = &app.banner {
        if at.elapsed() < Duration::from_secs(10) {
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
}

/// Day (or one venue) results of the main line and the box, 100 yen per combo.
fn tally(day: &Day, perms: &[[usize; 3]], venue: Option<u32>) -> Tally {
    let mut tl = Tally::default();
    let Some(res) = &day.results else { return tl };
    for it in day.items.iter().filter(|it| venue.map(|v| it.race.venue == v).unwrap_or(true)) {
        let (Some(p), Some(r)) = (&it.pred, res.get(&(it.race.venue, it.race.rno))) else { continue };
        let bx = model::box_combos(perms, &p.four);
        tl.races += 1;
        tl.line_ret += model::settle(perms, &p.line, r);
        tl.box_ret += model::settle(perms, &bx, r);
        if !r.void {
            if let Some(c) = r.combo {
                tl.line_hits += p.line.iter().any(|&i| perms[i] == c) as u32;
                tl.box_hits += bx.iter().any(|&i| perms[i] == c) as u32;
            }
        }
    }
    tl
}

/// "1-2-4 ◎" style text: ◎ main line hit, ○ box hit, × miss.
fn result_mark(perms: &[[usize; 3]], p: Option<&Prediction>, r: &data::RaceResult) -> (String, u16) {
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

#[allow(clippy::too_many_arguments)]
fn draw_detail(fb: &mut Fb, t: &Text, app: &App, ymd: &str, it: &Item, res: Option<&data::RaceResult>, sod: i64, pr: &Params, perms: &[[usize; 3]], vname: &str) {
    let r = &it.race;
    header(fb, t, app, &format!("{vname} {}R {}", r.rno, r.deadline));
    let mark = app.marks.contains(&race_key(ymd, r));
    if app.day_ofs == 0 {
        let left = deadline_sec(r).unwrap_or(0) - sod;
        t.draw_right(fb, 200.0, 0.0, &fmt_left(left), 13.0, if left < 300 { HI } else { FG });
    }
    let scr = app.scratched.get(&race_key(ymd, r)).cloned().unwrap_or_default();
    let adjusted = it.pred.as_ref().map(|p| if scr.is_empty() { p.clone() } else { model::select(pr, perms, p.p.clone(), &scr) });
    let Some(p) = &adjusted else {
        t.draw(fb, 8.0, 60.0, "このレースは番組表を読めなかったため予想がありません", 12.0, FG);
        footer(fb, t, "Esc戻る Z←C→前後");
        return;
    };
    // left: six boats
    t.draw(fb, 22.0, 17.0, "級", 11.0, DIM);
    t.draw_right(fb, 74.0, 17.0, "勝率", 11.0, DIM);
    t.draw_right(fb, 112.0, 17.0, "3着内%", 11.0, DIM);
    for j in 0..6 {
        let y = 31 + j as i32 * 15;
        let yf = y as f32 - 1.0;
        let inset = p.four.contains(&j);
        if inset {
            fb.rect(0, y - 1, 116, 15, rgb(28, 36, 52));
        }
        boat_badge(fb, t, 3, y, j as u32 + 1, 13);
        if scr.contains(&j) {
            t.draw(fb, 22.0, yf, "欠場", 12.0, RED);
            continue;
        }
        if let Some(b) = &r.boats[j] {
            t.draw(fb, 22.0, yf, &b.grade, 12.0, FG);
            t.draw_right(fb, 74.0, yf, &format!("{:.2}", b.nw), 12.0, FG);
        }
        t.draw_right(fb, 112.0, yf, &format!("{:.0}", p.top3[j] * 100.0), 12.0, if inset { HI } else { FG });
    }
    // right: star, line or box
    let x0 = 124.0;
    t.draw(fb, x0, 17.0, &stars(p.star), 14.0, if p.b1 { HI } else { STAR });
    if mark {
        t.draw_right(fb, fb.w as f32 - 4.0, 17.0, "印", 13.0, HI);
    }
    let ss = star_stat(pr, p.star);
    if !app.show_box {
        let hit = ss.map(|s| format!("本線6点 的中 約{:.0}%", s.line_hit * 100.0)).unwrap_or_default();
        t.draw(fb, x0, 34.0, &hit, 12.0, FG);
        for (k, &i) in p.line.iter().enumerate() {
            let x = x0 + (k / 3) as f32 * 98.0;
            let y = 52.0 + (k % 3) as f32 * 17.0;
            t.draw(fb, x, y, &combo_text(perms, i), 14.0, FG);
            t.draw(fb, x + 50.0, y + 2.0, &format!("{:.1}%", p.p[i] * 100.0), 11.0, DIM);
        }
        let roi = ss.map(|s| format!("過去の回収率 約{:.0}%", s.line_roi * 100.0)).unwrap_or_default();
        t.draw(fb, x0, 106.0, &roi, 11.0, DIM);
    } else {
        let hit = ss.map(|s| format!("ボックス24点 的中 約{:.0}%", s.box_hit * 100.0)).unwrap_or_default();
        t.draw(fb, x0, 34.0, &hit, 12.0, FG);
        let mut four = p.four.clone();
        four.sort();
        let s: Vec<String> = four.iter().map(|b| (b + 1).to_string()).collect();
        t.draw(fb, x0, 54.0, &format!("{} ボックス", s.join("・")), 16.0, FG);
        let roi = ss.map(|s| format!("過去の回収率 約{:.0}%", s.box_roi * 100.0)).unwrap_or_default();
        t.draw(fb, x0, 80.0, &roi, 11.0, DIM);
    }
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
    footer(fb, t, "B本線/ボックス S印 Z←C→前後 Esc戻る H説明");
}

/// 説明の画面のページ数(draw_help の pages と同じ数にする)。
const HELP_PAGES: usize = 4;

fn draw_help(fb: &mut Fb, t: &Text, app: &App, pr: &Params) {
    header(fb, t, app, "説明");
    let pages: Vec<Vec<String>> = vec![
        vec![
            "前日までの情報で3連単を予想します。".into(),
            "番組表・期別成績・グレード・選手の場ごとの成績".into(),
            "展示・気象・オッズは使いません。".into(),
            "4艇: 3着以内に入る確率の高い4艇".into(),
            "本線: 4艇の中で確率の高い6点".into(),
            "★: 本線が当たる見込みの5段階".into(),
            "場の一覧の★×N: その場の★5のレースの数".into(),
            "T: 今日・明日・昨日。昨日は結果と的中を表示".into(),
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
            "黄色の★: ボックス向きの目安".into(),
            "3着以内に入りやすい4艇が、1着になりやすい".into(),
            "上位4艇と同じで、順位の入れ替わりが大きい".into(),
            "レースです。過去の集計では、ボックスの".into(),
            "回収率が4ポイントほど高めでした。".into(),
            "それでも100%には届きません。".into(),
            "この目安は今も検証中です。".into(),
        ],
    ];
    debug_assert_eq!(pages.len(), HELP_PAGES);
    let page = &pages[app.help_page.min(pages.len() - 1)];
    for (i, l) in page.iter().enumerate() {
        t.draw(fb, 6.0, 20.0 + i as f32 * 17.0, l, 13.0, FG);
    }
    footer(fb, t, &format!("Z←C→ ページ {}/{}  Esc戻る", app.help_page + 1, pages.len()));
}

fn check_alerts(app: &mut App, store: &Store) {
    let (today, sod) = jst_now();
    let Some(day) = store.days.get(&today) else { return };
    for it in &day.items {
        let key = race_key(&today, &it.race);
        if !app.marks.contains(&key) {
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
        if !app.muted {
            play(stage, VOLUMES[app.vol]);
        }
    }
}


fn main() {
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
    let pr = model::params();
    let perms = model::perms();
    let mut keys = Keys::open();
    let store = Arc::new(Mutex::new(Store::default()));
    let refresh = Arc::new(AtomicBool::new(false));
    {
        let (s, r) = (store.clone(), refresh.clone());
        std::thread::spawn(move || loader(s, r));
    }
    let mut app = App {
        screen: Screen::Venues,
        back: Screen::Venues,
        day_ofs: 0,
        venue_sel: 0,
        race_sel: 0,
        scroll: 0,
        show_box: false,
        marks: HashSet::new(),
        alerted: HashSet::new(),
        banner: None,
        muted: false,
        vol: 1,
        status: read_status(),
        help_page: 0,
        scratched: HashMap::new(),
    };
    let mut backlight = Backlight::new();
    let mut last_input = Instant::now();
    let mut asleep = false;
    let mut status_at = Instant::now();
    let mut last_draw = Instant::now() - Duration::from_secs(10);
    while !STOP.load(Ordering::SeqCst) {
        let mut dirty = false;
        let mut pressed = keys.poll();
        if !pressed.is_empty() {
            last_input = Instant::now();
            if asleep {
                asleep = false;
                backlight.on();
                pressed.clear();
                dirty = true;
            }
        }
        let (today, _) = jst_now();
        for k in pressed {
            dirty = true;
            let ymd = add_days(&today, app.day_ofs);
            match (app.screen, k) {
                (_, KEY_Q) => STOP.store(true, Ordering::SeqCst),
                (_, KEY_M) => app.muted = !app.muted,
                (_, KEY_V) => {
                    app.vol = (app.vol + 1) % VOLUMES.len();
                    if !app.muted {
                        play(5, VOLUMES[app.vol]);
                    }
                }
                (_, KEY_R) => refresh.store(true, Ordering::SeqCst),
                (Screen::Help, KEY_ESC | KEY_BACKSPACE | KEY_H) => app.screen = app.back,
                (Screen::Help, KEY_LEFT | KEY_Z) => app.help_page = app.help_page.saturating_sub(1),
                (Screen::Help, KEY_RIGHT | KEY_C) => app.help_page = (app.help_page + 1).min(HELP_PAGES - 1),
                (s, KEY_H) => {
                    app.back = s;
                    app.screen = Screen::Help;
                    app.help_page = 0;
                }
                (Screen::Venues, KEY_ESC | KEY_BACKSPACE) => STOP.store(true, Ordering::SeqCst),
                (Screen::Venues, KEY_UP | KEY_F) => app.venue_sel = app.venue_sel.saturating_sub(1),
                (Screen::Venues, KEY_DOWN | KEY_X) => app.venue_sel += 1,
                (Screen::Venues, KEY_ENTER) => {
                    app.screen = Screen::Races;
                    app.scroll = 0;
                    // start at the next race of the day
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
                (Screen::Venues, KEY_T) => {
                    app.day_ofs = match app.day_ofs {
                        0 => 1,
                        1 => -1,
                        _ => 0,
                    };
                    app.venue_sel = 0;
                    app.scroll = 0;
                }
                (Screen::Races, KEY_T) => {
                    // switch the day and stay on the same venue if it races that day
                    let st = store.lock().unwrap();
                    let cur_v = st.days.get(&ymd).and_then(|d| venues_of(d).get(app.venue_sel).copied());
                    app.day_ofs = match app.day_ofs {
                        0 => 1,
                        1 => -1,
                        _ => 0,
                    };
                    let nymd = add_days(&today, app.day_ofs);
                    let pos = st.days.get(&nymd).and_then(|d| venues_of(d).iter().position(|v| Some(*v) == cur_v));
                    match pos {
                        Some(i) => {
                            app.venue_sel = i;
                            app.race_sel = 0;
                            app.scroll = 0;
                        }
                        None => {
                            app.screen = Screen::Venues;
                            app.venue_sel = 0;
                            app.scroll = 0;
                        }
                    }
                }
                (Screen::Races, KEY_ESC | KEY_BACKSPACE) => {
                    app.screen = Screen::Venues;
                    app.scroll = 0;
                }
                (Screen::Races, KEY_UP | KEY_F) => app.race_sel = app.race_sel.saturating_sub(1),
                (Screen::Races, KEY_DOWN | KEY_X) => app.race_sel += 1,
                (Screen::Races, KEY_ENTER) => app.screen = Screen::Detail,
                (Screen::Detail, KEY_ESC | KEY_BACKSPACE) => app.screen = Screen::Races,
                (Screen::Detail, KEY_LEFT | KEY_Z | KEY_UP | KEY_F) => app.race_sel = app.race_sel.saturating_sub(1),
                (Screen::Detail, KEY_RIGHT | KEY_C | KEY_DOWN | KEY_X) => app.race_sel += 1,
                (Screen::Detail, KEY_B) => app.show_box = !app.show_box,
                (Screen::Detail, 2..=7) => {
                    let j = (k - 2) as usize; // KEY_1 = 2 .. KEY_6 = 7
                    let st = store.lock().unwrap();
                    if let Some(day) = st.days.get(&ymd) {
                        let vs = venues_of(day);
                        if let Some(v) = vs.get(app.venue_sel) {
                            let its: Vec<&Item> = day.items.iter().filter(|it| it.race.venue == *v).collect();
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
                            let its: Vec<&Item> = day.items.iter().filter(|it| it.race.venue == *v).collect();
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
        let st = store.lock().unwrap();
        let before = app.banner.as_ref().map(|b| b.1);
        check_alerts(&mut app, &st);
        if app.banner.as_ref().map(|b| b.1) != before {
            // an alert wakes the screen and restarts the 30 s timer
            last_input = Instant::now();
            if asleep {
                asleep = false;
                backlight.on();
            }
        }
        if status_at.elapsed() >= Duration::from_secs(10) {
            app.status = read_status();
            status_at = Instant::now();
        }
        if !asleep && last_input.elapsed() >= SLEEP_AFTER {
            asleep = true;
            backlight.off();
        }
        if !asleep && (dirty || last_draw.elapsed() >= Duration::from_millis(500)) {
            draw(&mut fb, &text, &mut app, &st, &pr, &perms);
            drop(st);
            fb.flush();
            last_draw = Instant::now();
        } else {
            drop(st);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    backlight.on();
    fb.clear(BG);
    fb.flush();
}
