//! ゲームの「予想ゲーム」。この 1 週間に実際にあったレースから 10 レースを出題する。日付と選手名は、答え合わせまで隠す。
//! 3 連単を 1〜5 点選ぶと、1 レースにつき 1,000 点を買い目に等分して賭ける。着順・ST・進入・決まり手から展開を再生し、
//! 同じ点数を確率の高い順に買った「アプリの予想」と、残金を比べる。
use crate::ui::*;
use crate::{board, data, model};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

pub const RACES: usize = 10;
/// 1 レースに賭ける点と、選べる買い目の数。
const STAKE: u32 = 1000;
const MAX_PICKS: usize = 5;
/// 始めの残金。
const START: u32 = STAKE * RACES as u32;
/// 出題を集める日の数(多いほど偏らないが、読み込みに時間がかかる)。
const DAYS: usize = 3;

// ---------- 出題 ----------

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Row {
    name: String,
    grade: String,
    /// 全国の勝率と 2 連率、当地の勝率と 2 連率、モーター 2 連率、ボート 2 連率、平均 ST、展示タイム
    v: [f64; 8],
    /// 直前情報: スタート展示の進入(0 は分からない)、チルト、整備(大きな部品を替えたか)
    entry: u8,
    tilt: Option<f64>,
    work: String,
    major: bool,
}

/// 整備の欄。新品のプロペラと、替えた部品の数。
fn work_text(newprop: bool, parts: u8) -> String {
    match (newprop, parts) {
        (false, 0) => String::new(),
        (true, 0) => "新ペラ".into(),
        (false, n) => format!("部品{n}"),
        (true, n) => format!("新ペラ 部品{n}"),
    }
}

/// 風の強さと、スタートの向きから見た風向き(1〜16 の番号。5 が真後ろからの追い風)。
fn wind_text(wind: Option<f64>, dir: Option<u32>) -> String {
    let Some(w) = wind else { return "風-".into() };
    if w < 0.5 {
        return "無風".into();
    }
    let name = match dir {
        Some(d) if (1..=16).contains(&d) => match ((d as f64 - 5.0) * 22.5).to_radians().cos() {
            c if c > 0.5 => "追い風",
            c if c < -0.5 => "向かい風",
            _ => "横風",
        },
        _ => "風",
    };
    format!("{name}{w:.0}m")
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Question {
    ymd: String,
    venue: u32,
    rno: u32,
    title: String,
    wind: Option<f64>,
    wdir: Option<u32>,
    wave: Option<f64>,
    rows: [Row; 6],
    /// アプリの予想: 3 連単 120 通りの、確率の高い順
    ai: Vec<[usize; 3]>,
    combo: [usize; 3],
    yen: u32,
    kim: String,
    course: [usize; 6],
    st: [f64; 6],
    /// 着順に並べた艇。着のない艇は後ろ
    order: [usize; 6],
}

/// 1 レースを出題の形にする。返還・不成立・欠場のあるレースや、予想のないレースは出さない。
fn question(it: &crate::Item, ymd: &str, r: &data::RaceResult, pv: Option<&data::PreView>, perms: &[[usize; 3]]) -> Option<Question> {
    if !it.race.complete() || r.void || !r.refund.is_empty() || r.yen == 0 {
        return None;
    }
    let combo = r.combo?;
    let boats: Vec<&data::Boat> = it.race.boats.iter().flatten().collect();
    let d = crate::direct_from_result(r, pv);
    let direct = d.as_ref().and_then(|d| crate::direct_pred_from(it.x.as_ref()?, d, perms));
    let p = &direct.as_ref().or(it.pred.as_ref())?.p;
    let mut idx: Vec<usize> = (0..perms.len()).collect();
    idx.sort_by(|&a, &b| p[b].total_cmp(&p[a]));
    let mut q = Question {
        ymd: ymd.into(),
        venue: it.race.venue,
        rno: it.race.rno,
        title: it.race.name.clone(),
        wind: pv.and_then(|v| v.wind).or(r.wind),
        wdir: pv.and_then(|v| v.wdir),
        wave: pv.and_then(|v| v.wave).or(r.wave),
        ai: idx.into_iter().map(|i| perms[i]).collect(),
        combo,
        yen: r.yen,
        kim: r.kim.clone(),
        ..Default::default()
    };
    for (j, b) in boats.iter().enumerate() {
        q.rows[j] = Row { name: b.name.clone(), grade: b.grade.clone(), v: [b.nw, b.n2, b.lw, b.l2, b.motor2, b.boat2, it.avg_st[j], r.et[j]?], ..Default::default() };
        if let Some(v) = pv {
            let row = &mut q.rows[j];
            (row.entry, row.tilt, row.major) = (v.course[j], v.tilt[j], v.major[j]);
            row.work = work_text(v.newprop[j], v.nparts[j]);
        }
        q.course[j] = r.course[j]?;
        q.st[j] = r.st[j]?;
    }
    let mut order = [0, 1, 2, 3, 4, 5];
    order.sort_by_key(|&j| r.rank[j].unwrap_or(9));
    if order[..3] != combo {
        return None;
    }
    q.order = order;
    Some(q)
}

/// 過去の 1 日分。番組表と結果は、置いてあるものを使い、なければ公式サイトから取って置く。
fn day_questions(ymd: &str, today: &str, tables: &crate::Tables, pv: &HashMap<String, data::PreView>, pr: &model::Params, perms: &[[usize; 3]]) -> Result<Vec<Question>, String> {
    let keep = crate::add_days(today, -crate::PAST_DAYS);
    let prog = match crate::read_prog_cache(ymd) {
        Some(b) => b,
        None => {
            let b = data::fetch(&data::program_url(ymd))?;
            data::unlzh(&b)?;
            crate::write_prog_cache(ymd, &b, &keep);
            b
        }
    };
    let res = match crate::read_results_cache(ymd) {
        Some(b) => b,
        None => {
            let b = data::fetch(&data::results_url(ymd))?;
            data::unlzh(&b)?;
            crate::write_results_cache(ymd, &b, &keep);
            b
        }
    };
    let fan = crate::load_fan(&data::fan_for(ymd))?;
    let mut past = None;
    let day = crate::build_day(ymd, &prog, &fan, crate::table_for(ymd, tables, &mut past), pr, perms)?;
    let results = data::parse_results(&data::sjis(&data::unlzh(&res)?));
    Ok(day
        .items
        .iter()
        .filter_map(|it| {
            let r = results.get(&(it.race.venue, it.race.rno))?;
            question(it, ymd, r, pv.get(&format!("{ymd}-{}-{}", it.race.venue, it.race.rno)), perms)
        })
        .collect())
}

/// この 1 週間(今日を除く)から 10 レースを選ぶ。置いてある日を先に使い、足りないときだけ取りに行く。
fn collect(pv: HashMap<String, data::PreView>, mut rng: Rng) -> Result<Vec<Question>, String> {
    let (pr, perms, tables) = (model::params(), model::perms(), crate::Tables::load());
    let today = jst_now().0;
    let mut days: Vec<String> = (1..=crate::PAST_DAYS).map(|n| crate::add_days(&today, -n)).collect();
    rng.shuffle(&mut days);
    days.sort_by_key(|d| !(crate::prog_cache_path(d).exists() && crate::results_cache_path(d).exists()));
    let (mut all, mut used, mut err) = (vec![], 0, String::new());
    for d in days {
        if used == DAYS || crate::STOP.load(Ordering::SeqCst) {
            break;
        }
        match day_questions(&d, &today, &tables, &pv, &pr, &perms) {
            Ok(v) if !v.is_empty() => {
                all.extend(v);
                used += 1;
            }
            Ok(_) => {}
            Err(e) => err = e,
        }
    }
    if all.len() < RACES {
        return Err(if err.is_empty() { "出題できるレースが足りません".into() } else { err });
    }
    rng.shuffle(&mut all);
    all.truncate(RACES);
    Ok(all)
}

/// 締切時の 3 連単オッズ。
#[derive(Clone, Debug, Default, PartialEq)]
enum Odds {
    #[default]
    NotYet,
    Loading,
    /// 人気の順
    Ready(Vec<([usize; 3], f64)>),
    Failed(String),
}

/// 公式の 1 ページから、締切時のオッズを読む(10 秒ほどかかる)。ファイルには残さない。
fn fetch_odds(ymd: &str, venue: u32, rno: u32) -> Odds {
    let html = match data::fetch(&crate::odds::url(ymd, venue, rno)) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => return Odds::Failed(e),
    };
    odds_from(&html).unwrap_or_else(|| Odds::Failed("オッズを読めませんでした".into()))
}

fn odds_from(html: &str) -> Option<Odds> {
    let perms = model::perms();
    let mut v: Vec<([usize; 3], f64)> = crate::odds::parse(html, &perms)?.into_iter().zip(perms).filter_map(|(o, p)| Some((p, o?))).collect();
    v.sort_by(|a, b| a.1.total_cmp(&b.1));
    (!v.is_empty()).then_some(Odds::Ready(v))
}

/// 途中のゲームの、ファイルに残す分。オッズは残さず、続きを遊ぶときに読み直す。
#[derive(Serialize, Deserialize)]
struct Saved {
    qs: Vec<Question>,
    at: usize,
    picks: Vec<[usize; 3]>,
    log: Vec<(u32, u32)>,
}

struct Rng(u64);
impl Rng {
    fn new() -> Rng {
        Rng(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, (self.next() % (i as u64 + 1)) as usize);
        }
    }
}

// ---------- 進行 ----------

/// 買い目に 1,000 点を等分して賭けたときの払い戻し。当たる買い目は 1 つだけ。
fn payout(q: &Question, picks: &[[usize; 3]]) -> u32 {
    if picks.contains(&q.combo) {
        (q.yen as u64 * STAKE as u64 / 100 / picks.len() as u64) as u32
    } else {
        0
    }
}

/// 最後の残金の評価(10,000 点で始める)。
fn class(points: u32) -> &'static str {
    match points {
        20000.. => "予想の神様",
        12000.. => "名人",
        10000.. => "黒字達成",
        6000.. => "あと一歩",
        _ => "修行中",
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Title,
    Loading(Receiver<Result<Vec<Question>, String>>),
    Failed(String),
    Ask,
    Replay(Instant),
    Result,
    Final,
}

#[derive(Default)]
pub struct Quiz {
    phase: Phase,
    qs: Vec<Question>,
    at: usize,
    picks: Vec<[usize; 3]>,
    /// 出題の画面(0 が出走表、1 が直前情報、2 がオッズ)
    page: usize,
    /// レースごとのオッズと、いま読んでいるもの(1 度に 1 ページだけ)
    odds: Vec<Odds>,
    reading: Option<(usize, Receiver<Odds>)>,
    /// オッズを公式サイトへ読みに行くか(試験では行かない)
    pub online: bool,
    /// 入れている途中の買い目
    cur: Vec<usize>,
    /// 終わったレースの払い戻し(自分、アプリ)
    log: Vec<(u32, u32)>,
    pub best: Option<u32>,
    new_best: bool,
    /// 最高点を更新して、まだ保存していない(呼ぶ側が保存する)
    pub new_best_unsaved: bool,
    /// 進み具合が変わって、まだファイルに残していない(呼ぶ側が `store` を呼ぶ)
    pub save_due: bool,
    /// 当たって、まだ音を鳴らしていない(呼ぶ側が鳴らす)
    pub cheer: bool,
}

impl Quiz {
    /// 画面を細かく描き直す間か(読み込みか、展開の再生)。
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Loading(_) | Phase::Replay(_))
    }

    /// 残金(自分、アプリ)。始めの 10,000 点から、終わったレースの賭けた点を引き、払い戻しを足す。
    fn points(&self) -> (u32, u32) {
        let left = STAKE * (RACES - self.log.len()) as u32;
        self.log.iter().fold((left, left), |a, l| (a.0 + l.0, a.1 + l.1))
    }

    /// メニューに出す文。遊んでいる途中と、まだ記録のないときは残金、終えたあとは最高点。
    pub fn menu_label(&self) -> Label {
        match self.best {
            _ if self.playing() => {
                let p = self.points().0;
                Label { text: format!("残金 {}点", comma(p)), gain: Some(gain(p)), note: format!("{}/{RACES}R", self.at + 1) }
            }
            Some(b) => Label { text: format!("最高 {}点 {}", comma(b), class(b)), ..Default::default() },
            _ => Label { text: format!("残金 {}点", comma(START)), ..Default::default() },
        }
    }

    pub fn press(&mut self, now: Instant, pv: impl FnOnce() -> HashMap<String, data::PreView>) {
        match self.phase {
            Phase::Title | Phase::Failed(_) | Phase::Final => {
                let (tx, rx) = std::sync::mpsc::channel();
                let pv = pv();
                std::thread::spawn(move || {
                    let _ = tx.send(collect(pv, Rng::new()));
                });
                self.phase = Phase::Loading(rx);
            }
            Phase::Ask if !self.picks.is_empty() && self.cur.is_empty() => {
                self.phase = Phase::Replay(now);
                self.save_due = true;
            }
            Phase::Replay(_) => self.settle(),
            Phase::Result => {
                self.at += 1;
                self.picks.clear();
                self.page = 0;
                self.save_due = true;
                if self.at < self.qs.len() {
                    self.phase = Phase::Ask;
                    return;
                }
                let p = self.points().0;
                if self.best.is_none_or(|b| p > b) {
                    self.best = Some(p);
                    self.new_best = true;
                    self.new_best_unsaved = true;
                }
                self.phase = Phase::Final;
            }
            Phase::Ask | Phase::Loading(_) => {}
        }
    }

    fn begin(&mut self, qs: Vec<Question>) {
        (self.qs, self.at, self.page, self.new_best) = (qs, 0, 0, false);
        self.picks.clear();
        self.cur.clear();
        self.log.clear();
        self.odds = vec![Odds::NotYet; self.qs.len()];
        self.reading = None;
        self.phase = Phase::Ask;
        self.save_due = true;
    }

    /// いまのレースの払い戻し(自分、アプリ)。
    fn outcome(&self) -> (u32, u32) {
        let q = &self.qs[self.at];
        (payout(q, &self.picks), payout(q, &q.ai[..self.picks.len()]))
    }

    /// 遊んでいる途中か。
    pub fn playing(&self) -> bool {
        matches!(self.phase, Phase::Ask | Phase::Replay(_) | Phase::Result)
    }

    /// 途中のゲームをやめて、始めの画面に戻す。
    pub fn abandon(&mut self) {
        self.phase = Phase::Title;
        self.reading = None;
        let _ = std::fs::remove_file(data_path("quiz_save.json"));
    }

    /// 途中のゲームを残す。終えていれば、残してあるものを消す。
    pub fn store(&mut self) {
        self.save_due = false;
        self.store_to(&data_path("quiz_save.json"));
    }

    fn store_to(&self, path: &std::path::Path) {
        if matches!(self.phase, Phase::Final) {
            let _ = std::fs::remove_file(path);
        }
        if !self.playing() {
            return;
        }
        // 再生の間に終了しても、買い目を選び直せないように、答え合わせまで進めた形で残す
        let mut log = self.log.clone();
        if matches!(self.phase, Phase::Replay(_)) {
            log.push(self.outcome());
        }
        let Ok(b) = serde_json::to_vec(&Saved { qs: self.qs.clone(), at: self.at, picks: self.picks.clone(), log }) else { return };
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // 書いている途中で電源が切れても、前の内容が残るように、別の名前で書いてから入れ替える
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    /// 残してある途中のゲームを読み込む。
    pub fn resume(&mut self) {
        self.resume_from(&data_path("quiz_save.json"));
    }

    fn resume_from(&mut self, path: &std::path::Path) {
        let Some(v) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Saved>(&b).ok()) else { return };
        // 答え合わせまで進んだレースは、いまのレースの分も `log` にある
        let done = v.log.len() == v.at + 1;
        let ok = v.qs.len() == RACES && v.at < RACES && (done || v.log.len() == v.at) && v.picks.len() <= MAX_PICKS && (!done || !v.picks.is_empty()) && v.qs.iter().all(|q| q.ai.len() >= MAX_PICKS);
        if !ok {
            return;
        }
        self.begin(v.qs);
        (self.at, self.picks, self.log) = (v.at, v.picks, v.log);
        if done {
            self.phase = Phase::Result;
        }
        self.save_due = false;
    }

    fn settle(&mut self) {
        let got = self.outcome();
        self.log.push(got);
        self.cheer = got.0 > 0;
        self.phase = Phase::Result;
    }

    /// 1〜6 のキー。1 着から順に入れ、3 艇そろうと買い目になる。
    pub fn digit(&mut self, boat: usize) {
        if !matches!(self.phase, Phase::Ask) || self.picks.len() >= MAX_PICKS || self.cur.contains(&boat) {
            return;
        }
        self.cur.push(boat);
        if let [a, b, c] = self.cur[..] {
            self.cur.clear();
            if !self.picks.contains(&[a, b, c]) {
                self.picks.push([a, b, c]);
            }
        }
    }

    /// ← → で、出走表・直前情報・オッズを切り替える。読めなかったオッズは、開き直すともう一度読む。
    pub fn turn(&mut self, right: bool) {
        if !matches!(self.phase, Phase::Ask) {
            return;
        }
        let old = self.page;
        self.page = if right { (old + 1).min(2) } else { old.saturating_sub(1) };
        if self.page == 2 && old != 2 && matches!(self.odds[self.at], Odds::Failed(_)) {
            self.odds[self.at] = Odds::NotYet;
        }
    }

    pub fn title(&self) -> &'static str {
        match (&self.phase, self.page) {
            (Phase::Ask, 0) => "予想ゲーム 出走表 1/3",
            (Phase::Ask, 1) => "予想ゲーム 直前情報 2/3",
            (Phase::Ask, _) => "予想ゲーム オッズ 3/3",
            _ => "予想ゲーム",
        }
    }

    /// 次に読むオッズ。いまのレースを先に、読めたら 1 つ先のレースまで。
    fn next_odds(&self) -> Option<usize> {
        if self.reading.is_some() || !matches!(self.phase, Phase::Ask | Phase::Replay(_) | Phase::Result) {
            return None;
        }
        (self.at..(self.at + 2).min(self.qs.len())).find(|&i| self.odds[i] == Odds::NotYet && (i > self.at || matches!(self.phase, Phase::Ask)))
    }

    /// オッズの受け取りと、次の読み込み。画面が変わるとき true。
    fn step_odds(&mut self) -> bool {
        let mut changed = false;
        if let Some((i, rx)) = &self.reading {
            let got = match rx.try_recv() {
                Ok(o) => o,
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => Odds::Failed("オッズを読めませんでした".into()),
            };
            self.odds[*i] = got;
            self.reading = None;
            changed = true;
        }
        if let Some(i) = self.next_odds().filter(|_| self.online) {
            let (tx, rx) = std::sync::mpsc::channel();
            let q = &self.qs[i];
            let (ymd, venue, rno) = (q.ymd.clone(), q.venue, q.rno);
            std::thread::spawn(move || {
                let _ = tx.send(fetch_odds(&ymd, venue, rno));
            });
            self.odds[i] = Odds::Loading;
            self.reading = Some((i, rx));
            changed = true;
        }
        changed
    }

    /// 入れた数字を 1 つ消す。途中の数字がなければ、最後の買い目を消す。
    pub fn erase(&mut self) {
        if matches!(self.phase, Phase::Ask) && self.cur.pop().is_none() {
            self.picks.pop();
        }
    }

    /// 読み込みと再生を進める。画面が変わるとき true。
    pub fn tick(&mut self, now: Instant) -> bool {
        match &self.phase {
            Phase::Loading(rx) => match rx.try_recv() {
                Ok(Ok(qs)) => self.begin(qs),
                Ok(Err(e)) => self.phase = Phase::Failed(e),
                Err(TryRecvError::Disconnected) => self.phase = Phase::Failed("出題を読み込めませんでした".into()),
                Err(TryRecvError::Empty) => {}
            },
            Phase::Replay(from) if lead(now.saturating_duration_since(*from).as_secs_f64()) > GOAL + 90.0 => self.settle(),
            _ => {}
        }
        self.step_odds()
    }

    /// 再生の間のモーターの音(回転の高さ、強さ)。
    pub fn sound(&self) -> Option<(f32, f32)> {
        matches!(self.phase, Phase::Replay(_)).then_some((0.95, 0.6))
    }

    pub fn hint(&self) -> &'static str {
        match self.phase {
            Phase::Title | Phase::Failed(_) => "Enter 始める  Esc 戻る",
            Phase::Loading(_) => "Esc 戻る",
            Phase::Ask if self.picks.is_empty() || !self.cur.is_empty() => "Z←C→ 画面  1〜6 1着から順に  BS 消す",
            Phase::Ask => "Z←C→ 画面  1〜6 追加  BS 消す  Enter 決定",
            Phase::Replay(_) => "Enter 結果へ  V 音量  M 消音",
            Phase::Result => "Enter 次へ  Esc 戻る",
            Phase::Final => "Enter もう一度  Esc 戻る",
        }
    }
}

fn data_path(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".local/share/kyoteimania").join(name)
}
pub fn load_best() -> Option<u32> {
    std::fs::read_to_string(data_path("quiz_best")).ok()?.trim().parse().ok()
}
/// 最高点を残す。書くのは、更新したときだけ。
pub fn save_best(v: u32) {
    let p = data_path("quiz_best");
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, v.to_string());
}

// ---------- 展開の再生 ----------
// 1 周に縮めて、上から見た水面で見せる。左から右へスタートし、右の 1M、左の 2M を左回りに回ってゴールする。
// スタートの並びは実際の進入と ST、ゴールの並びは実際の着順。間の動きは、それをつないだもの。

const MX: [f64; 2] = [238.0, 82.0]; // 1M と 2M の x
const MY: f64 = 86.0;
const START_X: f64 = 150.0;
/// 道のりの単位は、円弧を回るときも含めて画素。円弧の長さは、どの艇も同じとみなす(角度をそろえる)。
const ARC: f64 = 94.0;
const GOAL: f64 = (MX[0] - START_X) + ARC + (MX[0] - MX[1]) + ARC + (START_X - MX[1]);
const SPEED: f64 = 80.0;

/// 0 秒ちょうどにスタートした艇の道のり。
fn lead(t: f64) -> f64 {
    -130.0 + SPEED * t
}

/// 道のり `s` と、ブイからの離れ `r` から、画面の位置と向き(右が 0、画面で反時計回り)。
fn place(s: f64, r: f64) -> (f64, f64, f64) {
    use std::f64::consts::PI;
    let (a, back) = (MX[0] - START_X, MX[0] - MX[1]);
    let turn = |s: f64| (s / ARC * PI).min(PI);
    if s < a {
        (START_X + s, MY + r, 0.0)
    } else if s < a + ARC {
        let f = turn(s - a);
        (MX[0] + r * f.sin(), MY + r * f.cos(), f)
    } else if s < a + ARC + back {
        (MX[0] - (s - a - ARC), MY - r, PI)
    } else if s < a + 2.0 * ARC + back {
        let f = turn(s - a - ARC - back);
        (MX[1] - r * f.sin(), MY - r * f.cos(), PI + f)
    } else {
        (MX[1] + s - (a + 2.0 * ARC + back), MY + r, 0.0)
    }
}

fn ease(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 再生の `t` 秒の、各艇の道のりとブイからの離れ。
fn boats_at(q: &Question, t: f64) -> [(f64, f64); 6] {
    let s = lead(t);
    // 1M の出口で着順の並びになる。抜きのレースは、1着と2着が 2M で入れ替わる
    let mut first = q.order;
    if q.kim == "抜き" {
        first.swap(0, 1);
    }
    let rank = |o: &[usize; 6], j: usize| o.iter().position(|&x| x == j).unwrap_or(5) as f64;
    let (m, late) = (ease(60.0, 230.0, s), ease(300.0, 440.0, s));
    std::array::from_fn(|j| {
        let k = rank(&first, j) * (1.0 - late) + rank(&q.order, j) * late;
        let gap = -q.st[j] * SPEED * (1.0 - m) - k * 17.0 * m;
        let r = (14.0 + 8.0 * (q.course[j] as f64 - 1.0)) * (1.0 - m) + (17.0 + 4.0 * k) * m;
        (s + gap, r)
    })
}

fn draw_replay(fb: &mut Fb, t: &Text, q: &Question, secs: f64) {
    board::water(fb, 0, 16, 138, secs as f32);
    for y in (MY as i32 + 8..152).step_by(4) {
        fb.rect(START_X as i32, y, 2, 2, FG);
    }
    let now = boats_at(q, secs);
    // 航跡 → ターンマークと艇(画面の奥から)
    for j in 0..6 {
        board::wake(fb, |k| {
            let p = boats_at(q, secs - 0.10 - 0.55 * k as f64)[j];
            let (x, y, _) = place(p.0, p.1);
            (x as f32, y as f32)
        });
    }
    let at = now.map(|b| place(b.0, b.1));
    let mut far: Vec<usize> = (0..6).collect();
    far.sort_by(|&a, &b| at[a].1.total_cmp(&at[b].1));
    let behind = |j: &&usize| at[**j].1 < MY;
    let draw = |fb: &mut Fb, j: usize| board::boat(fb, at[j].0 as f32, at[j].1 as f32, at[j].2 as f32, j);
    far.iter().filter(behind).for_each(|&j| draw(fb, j));
    MX.iter().for_each(|&x| board::mark(fb, x as i32, MY as i32 + 4));
    far.iter().filter(|j| !behind(j)).for_each(|&j| draw(fb, j));
    let mut by: Vec<usize> = (0..6).collect();
    by.sort_by(|&a, &b| now[b].0.total_cmp(&now[a].0));
    // いまの並び(真ん中の空いた水面)
    let s = lead(secs);
    let label = if s < 0.0 {
        "スタートへ"
    } else if s < 150.0 {
        "1マーク"
    } else if s < 300.0 {
        "バックストレッチ"
    } else if s < 430.0 {
        "2マーク"
    } else {
        "ゴール"
    };
    t.draw(fb, 160.0 - t.width(label, 13.0) / 2.0, 67.0, label, 13.0, FG);
    if s >= 150.0 {
        for (i, &j) in by.iter().enumerate() {
            boat_badge(fb, t, 115 + i as i32 * 15, 85, j as u32 + 1, 13);
        }
    }
}

// ---------- 画面 ----------

fn comma(n: u32) -> String {
    crate::with_commas(n)
}

/// 始めの残金と比べた増減。
fn gain(points: u32) -> i64 {
    points as i64 - START as i64
}

/// 増減の文と色(+1,234 は緑、-1,234 は橙、±0 は白)。
fn signed(v: i64) -> (String, u16) {
    let n = comma(v.unsigned_abs() as u32);
    match v {
        1.. => (format!("+{n}"), GREEN),
        0 => ("±0".into(), FG),
        _ => (format!("-{n}"), ORANGE),
    }
}

/// メニューの札の 2 行目: 文、増減、名前の右の小さな文(何レース目か)。
#[derive(Default, Debug, PartialEq)]
pub struct Label {
    pub text: String,
    pub gain: Option<i64>,
    pub note: String,
}

pub fn draw(fb: &mut Fb, t: &Text, g: &Quiz, now: Instant) {
    match &g.phase {
        Phase::Title => {
            let rows = [
                "この1週間の実際のレースから10レースを出題します。",
                "日付と選手名は、答え合わせまで隠します。",
                "出走表と直前情報を見て、3連単を1〜5点選びます。",
                "1レースに1,000点を賭け、買い目に等分します。",
                "点数を絞るほど、当たったときの払い戻しが増えます。",
                "同じ点数を買うアプリの予想と、残金を比べます。",
            ];
            for (i, l) in rows.iter().enumerate() {
                t.draw(fb, 6.0, 20.0 + i as f32 * 18.0, l, 12.5, if i == 2 { HI } else { FG });
            }
            if let Some(b) = g.best {
                t.draw(fb, 6.0, 131.0, &format!("最高 {}点 {}", comma(b), class(b)), 14.0, HI);
            }
        }
        Phase::Loading(_) => {
            t.draw(fb, 6.0, 70.0, "出題するレースを選んでいます…", 15.0, FG);
        }
        Phase::Failed(e) => {
            t.draw(fb, 6.0, 40.0, "出題できませんでした", 15.0, ORANGE);
            t.draw(fb, 6.0, 64.0, e, 12.5, FG);
            t.draw(fb, 6.0, 86.0, "Wi-Fi を確かめて、Enter でやり直してください。", 12.5, FG);
        }
        Phase::Ask => draw_ask(fb, t, g, &g.qs[g.at]),
        Phase::Replay(from) => draw_replay(fb, t, &g.qs[g.at], now.saturating_duration_since(*from).as_secs_f64()),
        Phase::Result => draw_result(fb, t, g, &g.qs[g.at]),
        Phase::Final => draw_final(fb, t, g),
    }
}

fn draw_ask(fb: &mut Fb, t: &Text, g: &Quiz, q: &Question) {
    let m = |v: Option<f64>, u: &str| v.map_or("-".into(), |x| format!("{x:.0}{u}"));
    t.draw(fb, 3.0, 17.0, &format!("{}/{RACES}", g.at + 1), 14.0, HI);
    let points = g.points().0;
    let (diff, c) = signed(gain(points));
    let x = 317.0 - t.width(&diff, 13.0);
    t.draw(fb, x, 18.0, &diff, 13.0, c);
    let money = format!("残金 {}", comma(points));
    let x = x - 6.0 - t.width(&money, 13.0);
    t.draw(fb, x, 18.0, &money, 13.0, FG);
    // 場と水面。残金の桁が多いときは、縮めて収める
    let place = format!("{} {} 波{}", crate::venue_name(q.venue), wind_text(q.wind, q.wdir), m(q.wave, "cm"));
    t.draw(fb, 44.0, 18.0, &place, (13.0 * (x - 50.0) / t.width(&place, 13.0)).min(13.0), FG);
    if g.page == 2 {
        draw_odds(fb, t, g);
        draw_picks(fb, t, g);
        return;
    }
    // 列: 見出しの 2 行、右端、値の番号、小数の桁、大きいほうがよいか。いちばんよい値は黄色
    type Col = (&'static str, &'static str, f32, usize, usize, bool);
    const CARD: [Col; 7] = [
        ("全国", "勝率", 76.0, 0, 2, true),
        ("全国", "2連率", 117.0, 1, 1, true),
        ("当地", "勝率", 153.0, 2, 2, true),
        ("当地", "2連率", 194.0, 3, 1, true),
        ("モーター", "2連率", 238.0, 4, 1, true),
        ("ボート", "2連率", 278.0, 5, 1, true),
        ("平均", "ST", 315.0, 6, 2, false),
    ];
    const LATE: [Col; 2] = [("モーター", "2連率", 70.0, 4, 1, true), ("展示", "タイム", 118.0, 7, 2, false)];
    let cols: &[Col] = if g.page == 0 { &CARD } else { &LATE };
    let line = |j: usize| 57.0 + j as f32 * 12.7;
    let head = |fb: &mut Fb, a: &str, b: &str, right: f32| {
        let w = t.width(a, 10.5).max(t.width(b, 10.5));
        for (i, s) in [a, b].into_iter().enumerate() {
            t.draw(fb, right - w / 2.0 - t.width(s, 10.5) / 2.0, 32.0 + i as f32 * 11.5, s, 10.5, GUIDE_BLUE);
        }
    };
    for &(a, b, right, k, dec, big) in cols {
        head(fb, a, b, right);
        let best = q.rows.iter().map(|r| if big { r.v[k] } else { -r.v[k] }).fold(f64::MIN, f64::max).abs();
        for (j, r) in q.rows.iter().enumerate() {
            t.draw_right(fb, right, line(j) - 3.0, &format!("{:.*}", dec, r.v[k]), 13.0, if r.v[k] == best { HI } else { FG });
        }
    }
    for (j, _) in q.rows.iter().enumerate() {
        boat_badge(fb, t, 4, line(j) as i32, j as u32 + 1, 12);
    }
    if g.page == 0 {
        for (j, r) in q.rows.iter().enumerate() {
            t.draw(fb, 22.0, line(j) - 3.0, &r.grade, 13.0, if r.grade == "A1" { HI } else { FG });
        }
    } else {
        head(fb, "スタート展示", "進入", 194.0);
        head(fb, "", "チルト", 234.0);
        head(fb, "", "整備", 284.0);
        for (j, r) in q.rows.iter().enumerate() {
            let y = line(j) - 3.0;
            // 枠と違うコースに入った艇と、大きな部品(ピストンなど)を替えた艇は黄色
            let entry = if r.entry == 0 { "-".into() } else { r.entry.to_string() };
            t.draw(fb, 160.0, y, &entry, 13.0, if r.entry as usize == j + 1 || r.entry == 0 { FG } else { HI });
            t.draw_right(fb, 233.0, y, &r.tilt.map_or("-".into(), |v| format!("{v:.1}")), 13.0, FG);
            t.draw(fb, 246.0, y + 0.5, &r.work, 12.0, if r.major { HI } else { FG });
        }
    }
    draw_picks(fb, t, g);
}

/// 締切時のオッズを、人気の順に 20 通り。数字を入れている途中は、その並びで始まる買い目だけにする。
fn draw_odds(fb: &mut Fb, t: &Text, g: &Quiz) {
    let list = match &g.odds[g.at] {
        Odds::Ready(v) => v,
        Odds::Failed(e) => {
            t.draw(fb, 6.0, 50.0, "オッズを読めませんでした", 14.0, ORANGE);
            t.draw(fb, 6.0, 72.0, &fit(t, e, 12.0, 308.0), 12.0, FG);
            t.draw(fb, 6.0, 92.0, "Z← で戻ってもう一度開くと、読み直します。", 12.0, FG);
            t.draw(fb, 6.0, 110.0, "オッズなしでも、買い目は選べます。", 12.0, FG);
            return;
        }
        _ => {
            t.draw(fb, 6.0, 60.0, "締切時のオッズを読んでいます…", 14.0, FG);
            t.draw(fb, 6.0, 82.0, "10秒ほどかかります。先に買い目を選べます。", 12.0, FG);
            return;
        }
    };
    let head: String = g.cur.iter().map(|b| format!("{}-", b + 1)).collect();
    let title = if head.is_empty() { "締切時のオッズ 人気順(数字を入れると絞れます)".to_string() } else { format!("締切時のオッズ {head} の人気順") };
    t.draw(fb, 4.0, 33.0, &title, 11.0, GUIDE_BLUE);
    for (i, (p, o)) in list.iter().filter(|(p, _)| p.starts_with(&g.cur)).take(20).enumerate() {
        let (x, y) = (4.0 + (i / 5) as f32 * 80.0, 47.0 + (i % 5) as f32 * 17.0);
        let (name, c) = if g.picks.contains(p) { (HI, HI) } else { (STAR, FG) };
        t.draw(fb, x, y, &combo_text(p), 12.5, name);
        t.draw_right(fb, x + 67.0, y, &if *o >= 1000.0 { format!("{o:.0}") } else { format!("{o:.1}") }, 13.0, c);
    }
}

/// 買い目の欄: 入れたものと、入れている途中のもの。
fn draw_picks(fb: &mut Fb, t: &Text, g: &Quiz) {
    for i in 0..MAX_PICKS {
        let x = 4 + i as i32 * 63;
        let now = i == g.picks.len();
        fb.rect(x, 135, 60, 18, if now { SEL } else { BAR });
        let s = match g.picks.get(i) {
            Some(p) => combo_text(p),
            None if now => (0..3).map(|k| g.cur.get(k).map_or("_".into(), |b| (b + 1).to_string())).collect::<Vec<_>>().join("-"),
            None => continue,
        };
        t.draw(fb, x as f32 + (60.0 - t.width(&s, 14.0)) / 2.0, 134.0, &s, 14.0, if now { HI } else { FG });
    }
}

fn combo_text(p: &[usize; 3]) -> String {
    format!("{}-{}-{}", p[0] + 1, p[1] + 1, p[2] + 1)
}

/// 幅に収まる所までで切る。
fn fit(t: &Text, s: &str, size: f32, w: f32) -> String {
    let mut s = s.to_string();
    while t.width(&s, size) > w {
        s.pop();
    }
    s
}

fn draw_result(fb: &mut Fb, t: &Text, g: &Quiz, q: &Question) {
    let day = format!("{}/{}({}) {} {}R {}", q.ymd[4..6].trim_start_matches('0'), q.ymd[6..].trim_start_matches('0'), crate::weekday(&q.ymd), crate::venue_name(q.venue), q.rno, q.title);
    t.draw(fb, 4.0, 17.0, &fit(t, &day, 12.0, 312.0), 12.0, FOOT);
    for (i, &j) in q.combo.iter().enumerate() {
        let x = 4 + i as i32 * 78;
        boat_badge(fb, t, x, 34, j as u32 + 1, 16);
        t.draw(fb, x as f32 + 19.0, 35.0, &fit(t, &q.rows[j].name, 11.0, 57.0), 11.0, FG);
    }
    t.draw_right(fb, 317.0, 34.0, &q.kim, 13.0, GUIDE_BLUE);
    t.draw(fb, 4.0, 52.0, &format!("3連単 {}円", comma(q.yen)), 15.0, HI);
    let last = g.log.last().copied().unwrap_or_default();
    let n = g.picks.len();
    let side: [(&str, &[[usize; 3]], u32); 2] = [("あなた", &g.picks, last.0), ("アプリ", &q.ai[..n], last.1)];
    for (i, (who, picks, got)) in side.into_iter().enumerate() {
        let y = 75.0 + i as f32 * 18.0;
        t.draw(fb, 4.0, y, who, 13.0, FG);
        for (k, p) in picks.iter().enumerate() {
            let hit = *p == q.combo;
            let x = 48 + k as i32 * 39;
            if hit {
                fb.rect(x - 2, y as i32 + 1, 37, 16, GREEN);
            }
            t.draw(fb, x as f32, y, &combo_text(p), 13.0, if hit { BG } else { DIM });
        }
        // このレースの増減(払い戻し − 賭けた 1,000 点)
        let (s, c) = signed(got as i64 - STAKE as i64);
        t.draw_right(fb, 317.0, y, &s, 13.0, c);
    }
    draw_score(fb, t, g, 116.0);
}

/// 残金と、レースごとの当たり外れ(自分、アプリ)。
fn draw_score(fb: &mut Fb, t: &Text, g: &Quiz, y: f32) {
    let p = g.points();
    for (i, (who, v)) in [("あなた", p.0), ("アプリ", p.1)].into_iter().enumerate() {
        let y = y + i as f32 * 18.0;
        t.draw(fb, 4.0, y, who, 13.0, FG);
        for k in 0..RACES {
            let c = match g.log.get(k) {
                Some(l) if [l.0, l.1][i] > 0 => GREEN,
                Some(_) => rgb(110, 110, 110),
                None => BAR,
            };
            fb.rect(48 + k as i32 * 15, y as i32 + 4, 12, 10, c);
        }
        let s = format!("{}点", comma(v));
        t.draw_right(fb, 317.0, y - 1.0, &s, 15.0, if v >= p.0.max(p.1) { HI } else { FG });
        let (d, c) = signed(gain(v));
        let right = 317.0 - t.width(&s, 15.0) - 5.0;
        t.draw_right(fb, right, y + 1.0, &d, (12.0 * (right - 200.0) / t.width(&d, 12.0)).min(12.0), c);
    }
}

fn draw_final(fb: &mut Fb, t: &Text, g: &Quiz) {
    let (me, ai) = g.points();
    let x = t.draw(fb, 6.0, 18.0, &format!("{}点", comma(me)), 28.0, HI);
    t.draw(fb, x + 10.0, 27.0, class(me), 18.0, HI);
    let hits = g.log.iter().filter(|l| l.0 > 0).count();
    t.draw(fb, 6.0, 54.0, &format!("{RACES}レース中 {hits}レース的中"), 14.0, FG);
    let (s, c) = match me.cmp(&ai) {
        std::cmp::Ordering::Greater => ("アプリの予想に勝ちました", GREEN),
        std::cmp::Ordering::Less => ("アプリの予想に負けました", ORANGE),
        std::cmp::Ordering::Equal => ("アプリの予想と引き分けです", FG),
    };
    t.draw(fb, 6.0, 74.0, s, 14.0, c);
    draw_score(fb, t, g, 97.0);
    if let Some(b) = g.best {
        let s = if g.new_best { "最高点を更新しました".to_string() } else { format!("最高 {}点", comma(b)) };
        t.draw(fb, 6.0, 135.0, &s, 13.0, if g.new_best { ORANGE } else { FOOT });
    }
}

// ---------- ゲームのメニュー ----------

/// メニューの項目(名前、説明)。
pub const GAMES: [(&str, &str); 2] = [("スタート勝負", "大時計に合わせてスタートを決める"), ("予想ゲーム", "実際のレースの3連単を当てる")];

/// 背景の絵(scripts/cg.rs で描いたもの)。320×170 の RGB565。
fn background() -> &'static Vec<u16> {
    static BGI: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    BGI.get_or_init(|| board::unpack_rgb565(include_bytes!("../model/menu_bg.gz")))
}

pub fn draw_menu(fb: &mut Fb, t: &Text, sel: usize, labels: [Label; 2], about: &str) {
    for (y, row) in background().chunks(320).enumerate().take(fb.h) {
        let n = fb.w.min(320);
        fb.buf[y * fb.stride..y * fb.stride + n].copy_from_slice(&row[..n]);
    }
    for (i, (name, _)) in GAMES.iter().enumerate() {
        let (x0, y0, on) = (6, 24 + i as i32 * 46, i == sel);
        for y in y0..y0 + 41 {
            for x in x0..x0 + 134 {
                let edge = x == x0 || y == y0 || x == x0 + 133 || y == y0 + 40;
                match (on, edge) {
                    (true, true) => fb.blend(x, y, HI, 1.0),
                    (true, false) => fb.blend(x, y, rgb(20, 60, 130), 0.80),
                    (false, true) => fb.blend(x, y, FG, 0.35),
                    (false, false) => fb.blend(x, y, BG, 0.55),
                }
            }
        }
        t.draw(fb, 14.0, y0 as f32 + 1.0, name, 17.0, if on { HI } else { FG });
        let l = &labels[i];
        t.draw_right(fb, 134.0, y0 as f32 + 6.0, &l.note, 11.5, FG);
        let (d, c) = l.gain.map(signed).unwrap_or_default();
        let size = (11.5 * 114.0 / t.width(&format!("{}{d}", l.text), 11.5).max(1.0)).min(11.5);
        let x = t.draw(fb, 14.0, y0 as f32 + 23.0, &l.text, size, FG);
        t.draw(fb, x + 5.0, y0 as f32 + 23.0, &d, size, c);
    }
    // 選んでいるゲームの説明と、下の案内の下地
    let w = t.width(about, 13.0) as i32 + 14;
    for y in 134..154 {
        for x in 0..w {
            fb.blend(x, y, BG, 0.55);
        }
    }
    fb.rect(0, 154, fb.w as i32, 16, BG);
    t.draw(fb, 6.0, 135.0, about, 13.0, FG);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_question(combo: [usize; 3], yen: u32) -> Question {
        let mut order = [0, 1, 2, 3, 4, 5];
        order.sort_by_key(|j| combo.iter().position(|c| c == j).unwrap_or(9));
        let mut ai = model::perms();
        ai.sort_by_key(|p| *p != [0, 1, 2]);
        Question {
            ymd: "20261118".into(), venue: 12, rno: 7, title: "予選".into(), wind: Some(3.0), wdir: Some(12), wave: Some(2.0),
            rows: std::array::from_fn(|j| Row { name: format!("選手{}", j + 1), grade: ["A1", "B1", "A2", "A1", "B1", "B2"][j].into(), v: [6.5 - j as f64 * 0.4, 45.2 - j as f64, 5.9 + j as f64 * 0.1, 100.0 - j as f64 * 9.0, 33.3 + j as f64, 41.0 - j as f64, 0.15 + j as f64 * 0.01, 6.80 + j as f64 * 0.02], entry: [1, 2, 4, 3, 5, 6][j], tilt: Some([-0.5, 0.0, 0.5, 3.0, -0.5, -0.5][j]), work: work_text(j == 1 || j == 3, [0, 0, 2, 3, 0, 1][j]), major: j == 2 }),
            ai, combo, yen, kim: "まくり差し".into(), course: [1, 2, 3, 4, 5, 6], st: [0.15, 0.17, 0.12, 0.09, 0.14, 0.20], order,
        }
    }

    fn typed(g: &mut Quiz, s: &str) {
        s.bytes().for_each(|b| g.digit((b - b'1') as usize));
    }

    #[test]
    fn ten_races_are_played_and_the_points_add_up() {
        let now = Instant::now();
        let none = HashMap::new;
        let mut g = Quiz::default();
        let label = |g: &Quiz| (g.menu_label().text, g.menu_label().gain, g.menu_label().note);
        assert_eq!(label(&g), ("残金 10,000点".into(), None, "".into()));
        // 1 レース目は 1-2-3 で 1,200 円、2 レース目は 4-1-2 で 9,870 円、あとは 1-2-3 で 600 円
        let qs = (0..RACES).map(|i| some_question(if i == 1 { [3, 0, 1] } else { [0, 1, 2] }, [1200, 9870, 600][i.min(2)])).collect();
        g.begin(qs);
        assert_eq!(label(&g), ("残金 10,000点".into(), Some(0), "1/10R".into()));
        g.press(now, none);
        assert!(matches!(g.phase, Phase::Ask), "買い目がなければ進まない");
        for (page, title) in [(1, "予想ゲーム 直前情報 2/3"), (2, "予想ゲーム オッズ 3/3"), (2, "予想ゲーム オッズ 3/3")] {
            g.turn(true);
            assert_eq!((g.page, g.title()), (page, title));
        }
        typed(&mut g, "1123"); // 同じ艇の 2 度目は入らない
        assert_eq!(g.picks, vec![[0, 1, 2]]);
        typed(&mut g, "12");
        g.press(now, none);
        assert!(matches!(g.phase, Phase::Ask), "入れている途中では進まない");
        g.erase();
        g.erase();
        typed(&mut g, "123");
        assert_eq!(g.picks.len(), 1, "同じ買い目は 1 つ");
        g.press(now, none);
        g.tick(now + std::time::Duration::from_secs(2));
        assert!(g.running() && g.sound().is_some());
        g.tick(now + std::time::Duration::from_secs(30));
        assert!(matches!(g.phase, Phase::Result) && g.cheer);
        assert_eq!(g.points(), (9000 + 12000, 9000 + 12000));
        g.press(now, none);
        assert_eq!(g.page, 0, "次のレースは、出走表から");
        typed(&mut g, "412456135246123"); // 5 点
        typed(&mut g, "5");
        assert_eq!((g.picks.len(), g.cur.len()), (5, 0), "6 点目は入らない");
        g.press(now, none);
        g.press(now, none); // 再生を飛ばす
        assert_eq!(label(&g), ("残金 39,740点".into(), Some(29740), "2/10R".into()));
        assert_eq!([-1000, 0, 29740].map(|v| signed(v).0), ["-1,000", "±0", "+29,740"]);
        assert_eq!(g.log[1], (19740, 0), "9,870 円を 5 点で買うと 1 点 200 点");
        g.press(now, none);
        for _ in 2..RACES {
            typed(&mut g, "654");
            g.press(now, none);
            g.press(now, none);
            assert!(!g.cheer);
            g.press(now, none);
        }
        assert!(matches!(g.phase, Phase::Final));
        assert_eq!(g.points(), (12000 + 19740, 12000 + 8 * 6000));
        assert!(g.new_best_unsaved && g.best == Some(31740));
        assert_eq!(label(&g), ("最高 31,740点 予想の神様".into(), None, "".into()));
    }

    #[test]
    fn the_replay_starts_in_course_order_and_finishes_in_the_real_order() {
        for kim in ["まくり差し", "抜き"] {
            let q = Question { kim: kim.into(), ..some_question([3, 0, 4], 5000) };
            let time = |s: f64| (s + 130.0) / SPEED;
            let at = |t: f64| boats_at(&q, t);
            let start = at(time(0.0));
            assert!((0..6).all(|j| (start[j].0 + q.st[j] * SPEED).abs() < 1e-9), "スタートの差は ST の差");
            assert!((1..6).all(|j| start[j].1 > start[j - 1].1), "内から進入の順");
            let end = at(time(GOAL));
            assert!(q.order.windows(2).all(|w| end[w[0]].0 > end[w[1]].0 + 10.0), "着順に並ぶ");
            let mid = at(time(280.0));
            assert_eq!(mid[0].0 > mid[3].0, kim == "抜き", "抜きは、2M まで 1着と2着が逆");
            // 道のりはなめらかで、位置が飛ばず、画面からはみ出さない
            let mut old: Option<[(f64, f64, f64); 6]> = None;
            for i in 0..200 {
                let p = at(i as f64 * 0.04).map(|b| place(b.0, b.1));
                assert!(p.iter().all(|b| b.1 > 22.0 && b.1 < 148.0 && b.0 < 312.0), "{p:?}");
                if let Some(o) = old {
                    assert!((0..6).all(|j| (p[j].0 - o[j].0).hypot(p[j].1 - o[j].1) < 9.0), "{i}");
                }
                old = Some(p);
            }
        }
    }

    #[test]
    fn a_race_with_a_refund_or_a_missing_value_is_not_asked() {
        let boat = data::Boat { grade: "A1".into(), nw: 6.0, ..Default::default() };
        let race = data::Race { venue: 1, rno: 1, boats: vec![Some(boat); 6], ..Default::default() };
        let perms = model::perms();
        let pred = model::Prediction { p: (0..120).map(|i| i as f64).collect(), ..Default::default() };
        let it = crate::Item { race, pred: Some(pred), grade: "Ippan".into(), avg_st: [0.15; 6], x: None, late: None, yellow_off: 0 };
        let ok = data::RaceResult {
            combo: Some([1, 0, 2]), yen: 900, et: [Some(6.8); 6], course: std::array::from_fn(|j| Some(j + 1)), st: [Some(0.1); 6],
            rank: [Some(2), Some(1), Some(3), None, Some(4), Some(5)], kim: "差し".into(), ..Default::default()
        };
        let q = question(&it, "20261118", &ok, None, &perms).unwrap();
        assert_eq!(q.order, [1, 0, 2, 4, 5, 3], "着のない艇は最後");
        assert_eq!(q.ai[0], perms[119], "確率の高い順");
        // 直前情報は、レースのあとの値(実際の進入)ではなく、締切前に公表された値を出す
        let pv = data::PreView { wind: Some(4.0), course: [1, 3, 2, 4, 5, 6], wdir: Some(5), tilt: [Some(-0.5); 6], nparts: [0, 2, 0, 0, 0, 0], major: [false, true, false, false, false, false], newprop: [true, false, false, false, false, false], ..Default::default() };
        let r = question(&it, "20261118", &ok, Some(&pv), &perms).unwrap();
        assert_eq!((r.rows[1].entry, r.course[1], r.rows[1].work.as_str(), r.rows[1].major), (3, 2, "部品2", true));
        assert_eq!((r.rows[0].work.as_str(), r.rows[0].tilt), ("新ペラ", Some(-0.5)));
        assert_eq!(wind_text(r.wind, r.wdir), "追い風4m");
        assert_eq!([Some(13), Some(9), None].map(|d| wind_text(Some(2.0), d)), ["向かい風2m", "横風2m", "風2m"]);
        assert!(question(&it, "20261118", &data::RaceResult { refund: vec![5], ..ok.clone() }, None, &perms).is_none());
        assert!(question(&it, "20261118", &data::RaceResult { void: true, ..ok.clone() }, None, &perms).is_none());
        assert!(question(&it, "20261118", &data::RaceResult { st: [None; 6], ..ok }, None, &perms).is_none());
    }

    #[test]
    fn a_game_can_be_continued_after_the_app_is_closed() {
        let path = std::env::temp_dir().join(format!("km-quiz-{}.json", std::process::id()));
        let now = Instant::now();
        let mut g = Quiz::default();
        g.begin((0..RACES).map(|i| some_question([0, 1, 2], 1000 + i as u32)).collect());
        assert!(g.save_due);
        let again = |g: &Quiz| {
            g.store_to(&path);
            let mut n = Quiz::default();
            n.resume_from(&path);
            assert_eq!(n.qs, g.qs);
            n
        };
        // 買い目を選んでいる途中
        typed(&mut g, "123214");
        let n = again(&g);
        assert!(matches!(n.phase, Phase::Ask) && n.picks == g.picks && n.at == 0 && n.odds.len() == RACES);
        // 再生の途中で閉じたら、答え合わせから(買い目は選び直せない)
        g.press(now, HashMap::new);
        assert!(g.save_due);
        let mut n = again(&g);
        assert!(matches!(n.phase, Phase::Result) && n.log == vec![(5000, 5000)]);
        n.press(now, HashMap::new);
        assert_eq!((n.at, n.picks.len(), n.points().0), (1, 0, 14000));
        assert_eq!(again(&n).menu_label(), n.menu_label());
        // 終えたら消える。壊れたファイルは使わない
        n.phase = Phase::Final;
        n.store_to(&path);
        assert!(!path.exists());
        for bad in ["", "{}", r#"{"qs":[],"at":0,"picks":[],"log":[]}"#] {
            std::fs::write(&path, bad).unwrap();
            let mut n = Quiz::default();
            n.resume_from(&path);
            assert!(!n.playing(), "{bad}");
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn odds_are_read_one_page_at_a_time_and_only_one_race_ahead() {
        let mut g = Quiz::default();
        g.begin((0..RACES).map(|_| some_question([0, 1, 2], 900)).collect());
        assert_eq!(g.next_odds(), Some(0), "いまのレースから");
        let (tx, rx) = std::sync::mpsc::channel();
        (g.odds[0], g.reading) = (Odds::Loading, Some((0, rx)));
        assert_eq!(g.next_odds(), None, "読んでいる間は、次を読まない");
        assert!(!g.tick(Instant::now()));
        tx.send(Odds::Failed("通信エラー".into())).unwrap();
        assert!(g.tick(Instant::now()), "届いたら描き直す");
        assert_eq!(g.next_odds(), Some(1), "失敗したレースは、勝手に読み直さない");
        g.odds[1] = Odds::Ready(vec![([0, 1, 2], 9.0)]);
        assert_eq!(g.next_odds(), None, "先読みは 1 レースまで");
        g.turn(true);
        g.turn(true);
        assert_eq!(g.next_odds(), Some(0), "オッズの画面を開き直すと、読み直す");
        // 公式のページの形から、人気の順に並べる(数字でないマスは除く)
        let cell = |i: usize| if i == 7 { "欠場".into() } else { format!("{}.5", 200 - i) };
        let html: String = (0..120).map(|i| format!("<td class=\"oddsPoint \">{}</td>", cell(i))).collect();
        let Some(Odds::Ready(v)) = odds_from(&html) else { panic!() };
        assert_eq!((v.len(), v[0]), (119, ([5, 4, 3], 81.5)));
        assert!(odds_from("<html></html>").is_none());
    }

    #[test]
    fn the_menu_background_fills_the_screen() {
        assert_eq!(background().len(), 320 * 170);
    }

    /// 実際のオッズのページ(ファイルを KYOTEI_ODDS_HTML に入れる)を読む(通常は実行しない)。
    #[test]
    #[ignore]
    fn a_real_odds_page_is_read() {
        let html = std::fs::read_to_string(std::env::var("KYOTEI_ODDS_HTML").unwrap()).unwrap();
        let Some(Odds::Ready(v)) = odds_from(&html) else { panic!("読めない") };
        let inv: f64 = v.iter().map(|x| 1.0 / x.1).sum();
        println!("{} 通り、1/オッズの合計 {inv:.3}", v.len());
        assert!(v.len() >= 24 && (1.2..1.45).contains(&inv), "控除率 25% なら、合計は 1.33 ほど");
    }

    /// 実際の 1 日分のファイルから出題を作る(通常は実行しない)。KYOTEI_DAY_DIR に番組表 bYYMMDD.lzh と結果 kYYMMDD.lzh、
    /// 期別成績 fan.lzh を置き、KYOTEI_DAY に日付(YYYYMMDD)を入れる。
    #[test]
    #[ignore]
    fn a_real_day_gives_enough_questions() {
        let (dir, ymd) = (std::env::var("KYOTEI_DAY_DIR").unwrap(), std::env::var("KYOTEI_DAY").unwrap());
        let read = |n: String| std::fs::read(format!("{dir}/{n}")).unwrap();
        let from = Instant::now();
        let fan = data::parse_fan(&data::unlzh(&read("fan.lzh".into())).unwrap());
        let perms = model::perms();
        let day = crate::build_day(&ymd, &read(format!("b{}.lzh", &ymd[2..])), &fan, None, &model::params(), &perms).unwrap();
        let res = data::parse_results(&data::sjis(&data::unlzh(&read(format!("k{}.lzh", &ymd[2..]))).unwrap()));
        let qs: Vec<Question> = day.items.iter().filter_map(|it| question(it, &ymd, res.get(&(it.race.venue, it.race.rno))?, None, &perms)).collect();
        println!("{ymd}: 番組 {} 結果 {} 出題 {} ({:?})", day.items.len(), res.len(), qs.len(), from.elapsed());
        assert!(qs.len() * 10 > day.items.len() * 7, "7 割より多くのレースを出題できる");
        for q in &qs {
            assert!(["逃げ", "差し", "まくり", "まくり差し", "抜き", "恵まれ"].contains(&q.kim.as_str()), "{}", q.kim);
            assert!(q.st.iter().all(|s| (0.0..1.0).contains(s)) && q.order[..3] == q.combo);
            assert!(q.rows.iter().all(|r| !r.name.is_empty() && r.v[7] > 6.0 && r.v[7] < 8.0));
            let mut c = q.course;
            c.sort();
            assert_eq!(c, [1, 2, 3, 4, 5, 6]);
        }
    }

    /// 端末なしで画面を描く(通常は実行しない)。KYOTEI_FONT と KYOTEI_PREVIEW_DIR が要る。
    #[test]
    #[ignore]
    fn preview_quiz() {
        let t = Text::load_from(&std::env::var("KYOTEI_FONT").unwrap()).unwrap();
        let out = std::env::var("KYOTEI_PREVIEW_DIR").unwrap();
        let now = Instant::now();
        let ago = |ms| now - std::time::Duration::from_millis(ms);
        let mk = |phase| Quiz {
            phase, qs: vec![some_question([3, 0, 1], 12340); 10], at: 3, picks: vec![[0, 1, 2], [3, 0, 1], [0, 3, 1], [3, 1, 0]], cur: vec![4],
            odds: vec![Odds::Ready(model::perms().into_iter().enumerate().map(|(i, p)| (p, 6.3 * 1.05f64.powi(i as i32))).collect()); 10],
            log: vec![(0, 2400), (4300, 0), (0, 0), (30850, 0)], best: Some(12800), ..Default::default()
        };
        let mut shots: Vec<(String, Quiz)> = vec![
            ("title".into(), mk(Phase::Title)), ("ask".into(), mk(Phase::Ask)), ("ask2".into(), Quiz { page: 1, ..mk(Phase::Ask) }), ("ask3".into(), Quiz { cur: vec![], page: 2, ..mk(Phase::Ask) }), ("ask4".into(), Quiz { page: 2, ..mk(Phase::Ask) }), ("ask5".into(), Quiz { page: 2, odds: vec![Odds::Loading; 10], ..mk(Phase::Ask) }),
            ("ask6".into(), Quiz { page: 2, odds: vec![Odds::Failed("通信エラー".into()); 10], ..mk(Phase::Ask) }), ("result".into(), mk(Phase::Result)),
            ("final".into(), Quiz { log: vec![(0, 2400), (4300, 0), (0, 0), (30850, 0), (0, 0), (0, 0), (0, 1500), (0, 0), (0, 0), (0, 0)], ..mk(Phase::Final) }),
        ];
        for ms in [1500, 2900, 4300, 6500, 7700] {
            shots.push((format!("replay{ms}"), mk(Phase::Replay(ago(ms)))));
        }
        let new_fb = || Fb { file: std::fs::File::open("/dev/null").unwrap(), w: 320, h: 170, stride: 320, buf: vec![0; 320 * 170] };
        let save = |fb: &Fb, name: &str| std::fs::write(format!("{out}/quiz_{name}.raw"), fb.buf.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        for (name, g) in shots {
            let mut fb = new_fb();
            draw(&mut fb, &t, &g, now);
            assert!(t.width(g.hint(), 13.0) <= 316.0, "{name}: 案内が 1 行に収まる");
            t.draw(&mut fb, 2.0, 154.0, g.hint(), 13.0, FOOT);
            save(&fb, &name);
        }
        for sel in 0..2 {
            let mut fb = new_fb();
            draw_menu(&mut fb, &t, sel, [Label { text: "最高 431点 A2級".into(), ..Default::default() }, Quiz { log: if sel == 0 { vec![(0, 0), (0, 0)] } else { vec![(125000, 0)] }, ..mk(Phase::Ask) }.menu_label()], GAMES[sel].1);
            t.draw(&mut fb, 2.0, 154.0, "F↑ X↓ 選ぶ  Enter 始める  Esc 戻る", 13.0, FOOT);
            save(&fb, &format!("menu{sel}"));
        }
    }
}
