//! ミニゲーム「スタート勝負」。割り当てられたモーターの癖を読み、スローかダッシュを選び、大時計を見て
//! レバーを握る。艇がスタートラインを通過した時刻(ST)と、そのときの速度で得点を競う。練習 2 本のあと、本番 5 走。
//! 本番の 3 走目の前に 1 度だけ、モーターを出足寄りか伸び寄りへ 1 段階整備できる。
//! 握った・放した時刻は、画面を描いた時刻ではなく、キーボードのドライバが記録した時刻を使う。
use crate::board;
use crate::ui::*;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// 1 本を始める所(0 秒までの秒数)。15 秒前に 12 秒針が動き出すのを見せる。
const SHOW: f64 = 17.0;
/// 本物の大時計で、1 分針が動き始める所(秒)。
const FULL: f64 = 60.0;
/// 12 秒針が動き始める所(0 秒までの秒数)。このとき 1 分針も左向きで、2 本が重なる。
const LONG_HAND_FROM: f64 = 15.0;
/// 始めに、1 分針を真上から `SHOW` 秒前の位置まで早送りする時間(秒)。この間のキーは数えない。
const WIND_UP: f64 = 0.8;

pub const PRACTICE: usize = 2;
pub const HEATS: usize = 5;
/// 整備を選ぶのは、本番の何走を終えたあとか。
const TUNE_AFTER: usize = 2;

// ---------- 艇の動き ----------

/// 助走の始めの速さと、レバーを放したときに落ち着く速さ(m/秒)。
const IDLE_V: f64 = 5.0;
/// 放したときの、速さの落ち方(秒)。
const COAST_TAU: f64 = 1.5;
/// 風 1m あたりの、最高速の増減(m/秒)。
const WIND_V: f64 = 0.08;

/// 助走の取り方。
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Mode {
    #[default]
    Slow,
    Dash,
}

impl Mode {
    fn dist(self) -> f64 {
        match self {
            Mode::Slow => 100.0,
            Mode::Dash => 180.0,
        }
    }
    /// 乗る艇(0〜5)。スローは 1〜3 号艇、ダッシュは 4〜6 号艇の、`i` を 3 で割った余りの所。
    fn boat(self, i: usize) -> usize {
        i % 3 + if self == Mode::Dash { 3 } else { 0 }
    }
    fn name(self) -> &'static str {
        match self {
            Mode::Slow => "スロー",
            Mode::Dash => "ダッシュ",
        }
    }
}

/// モーター。出足と伸びは 1〜5 で、足すといつも 6(引きの良し悪しで得点が決まらないようにする)。
#[derive(Clone, Copy, Debug)]
struct Motor {
    no: u32,
    start: u32,
    top: u32,
    tau: f64,  // 最高速に近づく速さ(秒。小さいほど出足がよい)
    vmax: f64, // 最高速(m/秒)
}

impl Motor {
    /// 数値は、スローとダッシュの期待点がつり合うように決めた(出足型はスロー、伸び型はダッシュが少し有利)。
    fn new(no: u32, start: u32) -> Motor {
        let top = 6 - start;
        Motor { no, start, top, tau: 4.1 - 0.5 * (start as f64 - 1.0), vmax: 22.0 + 0.48 * (top as f64 - 3.0) }
    }

    /// 整備のあとのモーター。`to` は -1 で出足寄り、1 で伸び寄り、0 でそのまま。もう動かせない向きなら None。
    /// 出足と伸びの和は 6 のまま、個体差も残る。
    fn tuned(self, to: i32) -> Option<Motor> {
        let start = u32::try_from(self.start as i32 - to).ok().filter(|s| (1..=5).contains(s))?;
        let (a, b) = (Motor::new(self.no, self.start), Motor::new(self.no, start));
        Some(Motor { tau: b.tau + self.tau - a.tau, vmax: b.vmax + self.vmax - a.vmax, ..b })
    }
}

/// レバーの操作(握った・放した時刻)から出す、艇の位置と速さ。画面の描き直しの間隔に左右されない。
#[derive(Clone, Debug)]
struct Drive {
    tau: f64,
    vmax: f64,
    log: Vec<(f64, bool)>, // (0 秒からの差、握ったか)。時刻の順
}

impl Drive {
    fn at(&self, t: f64) -> (f64, f64) {
        let (mut x, mut v) = (0.0, IDLE_V);
        for (i, &(from, on)) in self.log.iter().enumerate() {
            if t <= from {
                break;
            }
            let to = self.log.get(i + 1).map_or(t, |n| n.0.min(t));
            let dt = to - from;
            let (goal, tau) = if on { (self.vmax, self.tau) } else { (IDLE_V, COAST_TAU) };
            let e = (-dt / tau).exp();
            x += goal * dt + (v - goal) * tau * (1.0 - e);
            v = goal + (v - goal) * e;
        }
        (x, v)
    }
    /// `d` m 先のラインを通過した時刻。`until` までに届いていなければ None。
    fn cross(&self, d: f64, until: f64) -> Option<f64> {
        let mut lo = self.log.first()?.0;
        let mut hi = until;
        if self.at(hi).0 < d {
            return None;
        }
        for _ in 0..50 {
            let m = (lo + hi) / 2.0;
            if self.at(m).0 < d { lo = m } else { hi = m }
        }
        Some(hi)
    }
    fn on(&self) -> bool {
        self.log.last().is_some_and(|l| l.1)
    }
}

/// 握ったままで、ラインまでにかかる秒数。
fn full_time(tau: f64, vmax: f64, d: f64) -> f64 {
    Drive { tau, vmax, log: vec![(0.0, true)] }.cross(d, 60.0).unwrap_or(60.0)
}

// ---------- 判定と得点 ----------

/// スタートの結果。値は 0.01 秒を 1 とした数。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum St {
    Ok(u32),
    Flying(u32),
    Late,
}

impl St {
    /// 0 秒からの差(秒、早いとマイナス)を結果にする。0 秒から 1.0 秒までが正常、早ければ F、過ぎれば L。
    pub fn from_secs(t: f64) -> St {
        if t < 0.0 {
            St::Flying(((-t * 100.0).ceil() as u32).max(1))
        } else if t > 1.0 {
            St::Late
        } else {
            St::Ok((t * 100.0 + 1e-6).floor() as u32)
        }
    }
    pub fn label(&self) -> String {
        let f = |c: u32| if c >= 100 { format!("{}.{:02}", c / 100, c % 100) } else { format!(".{c:02}") };
        match self {
            St::Ok(c) => f(*c),
            St::Flying(c) => format!("F{}", f(*c)),
            St::Late => "L".into(),
        }
    }
    fn verdict(&self) -> &'static str {
        match self {
            St::Ok(0..=5) => "神業!",
            St::Ok(6..=12) => "好スタート",
            St::Ok(13..=20) => "まずまず",
            St::Ok(_) => "遅れ気味",
            St::Flying(_) => "フライング",
            St::Late => "出遅れ",
        }
    }
}

/// ST の点(.00 で 100 点、0.01 秒ごとに 2 点減る)と、伸びの点(ラインを通過した速さ)。F と L は 0 点。
fn points(st: St, v: f64) -> (u32, u32) {
    match st {
        St::Ok(c) => (100u32.saturating_sub(2 * c), (4.0 * (v - 16.0)).round().max(0.0) as u32),
        _ => (0, 0),
    }
}

/// メニューに出す最高点。
pub fn best_label(b: Option<u32>) -> Option<String> {
    b.map(|b| format!("最高 {b}点 {}", class(b)))
}

/// 本番の合計点の評価。
fn class(total: u32) -> &'static str {
    match total {
        440.. => "A1級",
        380.. => "A2級",
        280.. => "B1級",
        _ => "B2級",
    }
}

// ---------- 進行 ----------

#[derive(Clone, Copy, PartialEq, Debug)]
struct Done {
    st: St,
    secs: f64,
    pts: (u32, u32),
    /// 初めに握った時刻(0 秒の何秒前か)と、途中で放した回数
    grip: Option<f64>,
    lets: usize,
}

#[derive(Default)]
enum Phase {
    #[default]
    Title,
    Setup,
    Run { zero: Instant, drive: Drive },
    Result(Done),
    /// 整備の選択(-1 で出足寄り、0 でそのまま、1 で伸び寄り)
    Tune(i32),
    Final,
}

#[derive(Default)]
pub struct Game {
    phase: Phase,
    rng: u64,
    motor: Option<Motor>,
    run: usize, // 0 から。はじめの 2 本が練習
    mode: Mode,
    wind: i32, // 追い風が正、向かい風が負(m)
    boat: usize,
    others: [u32; 6], // 相手の ST(自分の所は使わない)
    /// 放さずに走ったときの、握ってからラインまでの秒数と、そのときの風(スロー、ダッシュ)
    learned: [Option<(f64, i32)>; 2],
    /// `learned` が整備の前に測ったものか(スロー、ダッシュ)
    stale: [bool; 2],
    tuned: bool, // 整備でモーターを変えたか
    heats: Vec<Done>,
    pub best: Option<u32>,
    new_best: bool,
    /// 最高点を更新して、まだ保存していない(呼ぶ側が保存する)
    pub new_best_unsaved: bool,
}

impl Game {
    fn next(&mut self) -> f64 {
        if self.rng == 0 {
            self.rng = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0) | 1;
        }
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }
    /// 平均 0、ばらつき 1 ほどの乱数。
    fn normal(&mut self) -> f64 {
        (0..12).map(|_| self.next()).sum::<f64>() - 6.0
    }

    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Run { .. })
    }

    fn total(&self) -> u32 {
        self.heats.iter().map(|d| d.pts.0 + d.pts.1).sum()
    }
    /// 本番の、フライングと出遅れの本数。
    fn fouls(&self) -> usize {
        self.heats.iter().filter(|d| !matches!(d.st, St::Ok(_))).count()
    }

    /// フライングと出遅れが、合わせて 2 本で失格。級は付けず、最高点にも残さない。
    fn disqualified(&self) -> bool {
        self.fouls() >= 2
    }

    fn new_series(&mut self) {
        let no = 11 + (self.next() * 65.0) as u32;
        let start = 1 + (self.next() * 5.0) as u32 % 5;
        let mut m = Motor::new(no, start);
        // 表の 5 段階には出ない、少しの個体差。練習で確かめる
        m.tau += (self.next() - 0.5) * 0.10;
        m.vmax += (self.next() - 0.5) * 0.16;
        self.motor = Some(m);
        self.run = 0;
        self.learned = [None; 2];
        self.stale = [false; 2];
        self.tuned = false;
        self.heats.clear();
        self.new_best = false;
        self.new_run();
    }

    fn new_run(&mut self) {
        self.wind = (self.next() * 9.0) as i32 - 4;
        self.boat = self.mode.boat((self.next() * 3.0) as usize);
        // 相手の ST は、平均 .15・ばらつき .05 ほどの乱数(実在の選手の値ではない)
        for j in 0..6 {
            self.others[j] = (15.0 + 5.0 * self.normal()).round().clamp(1.0, 40.0) as u32;
        }
        self.phase = Phase::Setup;
    }

    /// ← → で、スローとダッシュを選ぶ。整備のときは、出足寄り・そのまま・伸び寄りを選ぶ。
    pub fn choose(&mut self, dash: bool) {
        if let Phase::Tune(to) = &mut self.phase {
            let next = (*to + if dash { 1 } else { -1 }).clamp(-1, 1);
            if self.motor.is_some_and(|m| m.tuned(next).is_some()) {
                *to = next;
            }
        }
        if matches!(self.phase, Phase::Setup) {
            self.mode = if dash { Mode::Dash } else { Mode::Slow };
            self.boat = self.mode.boat(self.boat);
        }
    }

    /// Enter か Space が押された。走っている間は、レバーを握る。
    pub fn press(&mut self, at: Instant) {
        match &mut self.phase {
            Phase::Title | Phase::Final => self.new_series(),
            Phase::Setup => {
                let m = self.motor.unwrap_or(Motor::new(11, 3));
                let sway = 1.0 + 0.004 * self.normal(); // その回の水面のむら
                let drive = Drive { tau: m.tau, vmax: (m.vmax + WIND_V * self.wind as f64) * sway, log: vec![] };
                self.phase = Phase::Run { zero: at + Duration::from_secs_f64(SHOW + WIND_UP), drive };
            }
            Phase::Run { zero, drive } => {
                let t = secs_from(*zero, at);
                if t >= -SHOW && !drive.on() {
                    drive.log.push((t, true));
                }
            }
            Phase::Result(_) => {
                self.run += 1;
                if self.run >= PRACTICE + HEATS || self.disqualified() {
                    let t = self.total();
                    if !self.disqualified() && self.best.is_none_or(|b| t > b) {
                        self.best = Some(t);
                        self.new_best = true;
                        self.new_best_unsaved = true;
                    }
                    self.phase = Phase::Final;
                } else if self.run == PRACTICE + TUNE_AFTER {
                    self.phase = Phase::Tune(0);
                } else {
                    self.new_run();
                }
            }
            Phase::Tune(to) => {
                if *to != 0 {
                    self.motor = self.motor.and_then(|m| m.tuned(*to));
                    self.stale = [true; 2];
                    self.tuned = true;
                }
                self.new_run();
            }
        }
    }

    /// Enter か Space が放された。
    pub fn release(&mut self, at: Instant) {
        if let Phase::Run { zero, drive } = &mut self.phase {
            if drive.on() {
                let from = drive.log.last().map_or(0.0, |l| l.0);
                drive.log.push((secs_from(*zero, at).max(from), false));
            }
        }
    }

    /// ラインの通過か、1.0 秒の過ぎを調べる。
    pub fn tick(&mut self, now: Instant) {
        let Phase::Run { zero, drive } = &self.phase else { return };
        let t = secs_from(*zero, now);
        match drive.cross(self.mode.dist(), t) {
            Some(c) => {
                let drive = drive.clone();
                self.finish(c, &drive);
            }
            None if t > 1.0 => {
                let drive = drive.clone();
                self.finish(1.001, &drive);
            }
            None => {}
        }
    }

    fn finish(&mut self, t: f64, drive: &Drive) {
        let st = St::from_secs(t);
        // 風で得をした分は、伸びの点に入れない
        let v = drive.at(t).1 - WIND_V * self.wind as f64;
        let lets = drive.log.iter().filter(|l| !l.1 && l.0 < t).count();
        let grip = drive.log.first().map(|l| -l.0);
        if let (Some(g), 0, true) = (grip, lets, st != St::Late) {
            self.learned[self.mode as usize] = Some((g + t, self.wind));
            self.stale[self.mode as usize] = false;
        }
        let d = Done { st, secs: t.min(1.0), pts: points(st, v), grip, lets };
        if self.run >= PRACTICE {
            self.heats.push(d);
        }
        self.phase = Phase::Result(d);
    }

    /// 走っている途中で画面を離れたら、出遅れとして扱う(やり直しはできない)。
    pub fn leave(&mut self) {
        if let Phase::Run { drive, .. } = &self.phase {
            let drive = drive.clone();
            self.finish(1.001, &drive);
        }
    }

    /// 走っている間の、モーターの唸り(回転の高さ、強さ)。待機中は低く、握ると跳ね上がり、速さとともに高くなる。
    pub fn sound(&self, now: Instant) -> Option<(f32, f32)> {
        let Phase::Run { zero, drive } = &self.phase else { return None };
        if drive.log.is_empty() {
            return Some((0.28, 0.45));
        }
        let v = ((drive.at(secs_from(*zero, now)).1 - IDLE_V) / (22.0 - IDLE_V)).clamp(0.0, 1.2) as f32;
        // 伸びのよいモーターほど、回りきったときの音が高い
        let tone = 1.0 + 0.03 * (self.motor.map_or(3, |m| m.top) as f32 - 3.0);
        Some(if drive.on() { ((0.62 + 0.38 * v) * tone, 0.9) } else { (0.30 + 0.25 * v, 0.5) })
    }

    /// 6 艇の中で何番目に早いか(同じ ST は同じ順位)。F と L は順位なし。
    fn rank(&self, me: St) -> Option<usize> {
        let St::Ok(c) = me else { return None };
        Some(1 + (0..6).filter(|&j| j != self.boat && self.others[j] < c).count())
    }

    pub fn hint(&self) -> &'static str {
        match self.phase {
            Phase::Title => "Enter 始める  V 音量  M 消音  Esc 戻る",
            Phase::Setup => "Z←C→ 助走  Enter 出走  V 音量  Esc 戻る",
            Phase::Run { .. } => "Enter 押す=握る 離す=放る  V 音量",
            Phase::Result(_) => "Enter 次へ  V 音量  M 消音  Esc 戻る",
            Phase::Tune(_) => "Z←C→ 整備  Enter 決定  V 音量  Esc 戻る",
            Phase::Final => "Enter もう一度  Esc 戻る",
        }
    }
}

fn best_path() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".local/share/kyoteimania/start_game_best")
}
pub fn load_best() -> Option<u32> {
    std::fs::read_to_string(best_path()).ok()?.trim().parse().ok()
}
/// 最高点を残す。書くのは、更新したときだけ。
pub fn save_best(v: u32) {
    let p = best_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, v.to_string());
}

fn secs_from(zero: Instant, at: Instant) -> f64 {
    if at >= zero { (at - zero).as_secs_f64() } else { -(zero - at).as_secs_f64() }
}

// ---------- 大時計 ----------

const TOP: i32 = 16; // 見出しの下
const CW: i32 = 156;
const CH: i32 = 137;
/// 文字盤の中心と半径(画面の座標)。
const CX: f32 = 80.0;
const CY: f32 = 90.0;
const RAD: f32 = 60.0;

const YELLOW: [f32; 3] = [255.0, 226.0, 0.0];

/// 多角形(頂点は順番どおり)の中か。
fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut c = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let ((xi, yi), (xj, yj)) = (poly[i], poly[j]);
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            c = !c;
        }
        j = i;
    }
    c
}

/// 真上を 0 度として時計回りの角度 `deg`、中心からの距離 `r`、進む向きに直角のずれ `off` の点。
fn polar(deg: f32, r: f32, off: f32) -> (f32, f32) {
    let (s, c) = deg.to_radians().sin_cos();
    (CX + s * r + c * off, CY - c * r + s * off)
}

/// 大時計の背景と文字盤の色(針を除く)。
fn scene(x: f32, y: f32, marks: &[[(f32, f32); 3]]) -> [f32; 3] {
    let grey = |v: f32| [v, v, v * 1.03];
    let d = ((x - CX).powi(2) + (y - CY).powi(2)).sqrt();
    if d <= RAD {
        for m in marks {
            if inside(m, x, y) {
                return YELLOW;
            }
        }
        // 一段くぼんだ内側の盤。左上の縁に影、右下の縁に光が入る
        let light = ((x - CX) + (y - CY)) / (d.max(1.0) * 1.414);
        let rim = 48.0;
        if d > RAD - 1.2 {
            return grey(62.0 - 26.0 * light);
        }
        if (d - rim).abs() < 1.1 {
            return grey(26.0 + 34.0 * light);
        }
        return if d < rim { grey(27.0 - 5.0 * (y - CY) / RAD) } else { grey(36.0 - 6.0 * (y - CY) / RAD) };
    }
    // 時計の箱と、上のひさし、留め具
    for bx in [CX - 14.0, CX + 14.0] {
        let b = ((x - bx).powi(2) + (y - 23.5).powi(2)).sqrt();
        if b < 1.8 {
            return grey(215.0 - 45.0 * b);
        }
    }
    if (CX - 36.0..CX + 36.0).contains(&x) && (19.0..27.0).contains(&y) {
        return grey(if y < 20.2 { 95.0 } else { 34.0 });
    }
    if (CX - 30.0..CX + 30.0).contains(&x) && (27.0..CY).contains(&y) {
        return grey(22.0);
    }
    if (CX - 46.0..CX + 46.0).contains(&x) && y >= CY {
        return grey(if (x - (CX - 46.0)).min(CX + 46.0 - x) < 1.2 { 58.0 } else { 20.0 });
    }
    // 空、対岸のスタンド、水面
    if y < 62.0 {
        let k = (y - 16.0) / 46.0;
        [120.0 + 70.0 * k, 165.0 + 45.0 * k, 205.0 + 25.0 * k]
    } else if y < 70.0 {
        grey(222.0 - 6.0 * (y - 62.0))
    } else if y < 98.0 {
        if (y - 70.0) % 9.0 < 2.0 { grey(150.0) } else if (x + 100.0) % 11.0 < 1.5 { grey(120.0) } else { [84.0, 98.0, 112.0] }
    } else if y < 104.0 {
        [58.0, 104.0, 62.0]
    } else {
        let k = (y - 104.0) / 50.0;
        let w = ((x * 0.35 + y * 1.9).sin() * (y * 0.9 - x * 0.12).sin()).max(0.0) * 38.0;
        [40.0 - 14.0 * k + w, 112.0 - 34.0 * k + w, 140.0 - 34.0 * k + w]
    }
}

/// 針のない大時計の絵。1 画素を 4×4 に分けて描き、初めて使うときに 1 回だけ作る。
fn face(t: &Text) -> &'static Vec<u16> {
    static FACE: OnceLock<Vec<u16>> = OnceLock::new();
    FACE.get_or_init(|| {
        // 1 秒ごとの黄色い三角(先が内向き)。0 秒は大きい
        let marks: Vec<[(f32, f32); 3]> = (0..12)
            .map(|i| {
                let a = i as f32 * 30.0;
                let (len, half) = match i {
                    0 => (13.0, 4.6),
                    2 | 5 | 8 | 10 => (10.5, 4.2),
                    _ => (8.0, 3.0),
                };
                [polar(a, 58.0, -half), polar(a, 58.0, half), polar(a, 58.0 - len, 0.0)]
            })
            .collect();
        let mut buf = vec![0u16; (CW * CH) as usize];
        for py in 0..CH {
            for px in 0..CW {
                let mut s = [0.0f32; 3];
                for k in 0..16 {
                    let c = scene(px as f32 + (k % 4) as f32 / 4.0 + 0.125, (py + TOP) as f32 + (k / 4) as f32 / 4.0 + 0.125, &marks);
                    (0..3).for_each(|i| s[i] += c[i] / 16.0);
                }
                buf[(py * CW + px) as usize] = rgb(s[0] as u8, s[1] as u8, s[2] as u8);
            }
        }
        // 数字: 10(10 秒前)と 5(5 秒前)。文字を描く関数を使うため、画面と同じ形の一時の領域に描いてから戻す
        let digits = |fb: &mut Fb| {
            for (s, deg) in [("10", 60.0), ("5", 210.0)] {
                let (x, y) = polar(deg, 34.0, 0.0);
                let w = t.width(s, 19.0);
                for dx in [0.0, 0.6] {
                    t.draw(fb, x - w / 2.0 + dx, y - 14.0, s, 19.0, rgb(245, 245, 245));
                }
            }
        };
        if let Ok(file) = std::fs::File::open("/dev/null") {
            let (w, h) = (CW as usize, (CH + TOP) as usize);
            let mut tmp = Fb { file, w, h, stride: w, buf: vec![0; w * h] };
            tmp.buf[TOP as usize * w..].copy_from_slice(&buf);
            digits(&mut tmp);
            buf.copy_from_slice(&tmp.buf[TOP as usize * w..]);
        }
        buf
    })
}

/// 針を描く。`shape` は(中心からの距離、半分の幅)の並び。先から根元の順。
fn hand(fb: &mut Fb, deg: f32, shape: &[(f32, f32)], c: u16, dx: f32, dy: f32, alpha: f32) {
    let mut poly: Vec<(f32, f32)> = shape.iter().map(|&(r, h)| polar(deg, r, h)).collect();
    poly.extend(shape.iter().rev().map(|&(r, h)| polar(deg, r, -h)));
    poly.iter_mut().for_each(|p| *p = (p.0 + dx, p.1 + dy));
    let lim = |f: fn(f32, f32) -> f32, a: f32, y: bool| poly.iter().map(|p| if y { p.1 } else { p.0 }).fold(a, f);
    let (x0, x1) = (lim(f32::min, 1e9, false) as i32, lim(f32::max, -1e9, false) as i32 + 1);
    let (y0, y1) = (lim(f32::min, 1e9, true) as i32, lim(f32::max, -1e9, true) as i32 + 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let n = (0..16).filter(|k| inside(&poly, x as f32 + (k % 4) as f32 / 4.0 + 0.125, y as f32 + (k / 4) as f32 / 4.0 + 0.125)).count();
            fb.blend(x, y, c, n as f32 / 16.0 * alpha);
        }
    }
}

/// 2 本の針の角度(真上が 0 度、時計回り)。`t` は 0 秒からの差(秒)。
/// 1 分針は 1 分前に真上から動き、12 秒針は左向きで待って、15 秒前に 1 分針と重なった所から動く。0 秒で 2 本とも真上に来る。
fn angles(t: f64) -> (f32, f32) {
    let min = t.max(-FULL) * 6.0;
    let sec = t.max(-LONG_HAND_FROM) * 30.0;
    (min.rem_euclid(360.0) as f32, sec.rem_euclid(360.0) as f32)
}

/// 大時計。針の角度は `angles` で出したもの。
fn draw_clock(fb: &mut Fb, t: &Text, (min, sec): (f32, f32)) {
    let f = face(t);
    for y in 0..CH {
        let to = (y + TOP) as usize * fb.stride;
        let from = (y * CW) as usize;
        fb.buf[to..to + CW as usize].copy_from_slice(&f[from..from + CW as usize]);
    }
    const LONG: [(f32, f32); 4] = [(47.0, 0.8), (30.0, 3.0), (4.0, 5.0), (-4.0, 3.6)];
    const MINUTE: [(f32, f32); 3] = [(48.0, 0.7), (0.0, 3.0), (-10.0, 2.2)];
    // 影 → 1 分針 → 12 秒針
    hand(fb, min, &MINUTE, 0, 1.5, 2.0, 0.55);
    hand(fb, min, &MINUTE, rgb(240, 240, 236), 0.0, 0.0, 1.0);
    hand(fb, sec, &LONG, 0, 1.5, 2.0, 0.55);
    hand(fb, sec, &LONG, rgb(255, 226, 0), 0.0, 0.0, 1.0);
}

// ---------- 画面 ----------

const PX: f32 = 163.0; // 右の欄の左端
/// 水面の欄: スタートラインの x と、1m あたりの画素、艇の行の高さ。
const LINE: i32 = 300;
const PER_M: f64 = 0.72;
const LANE: i32 = 13;

fn wind_label(w: i32) -> String {
    match w {
        0 => "無風".into(),
        1.. => format!("追い風{w}m"),
        _ => format!("向かい風{}m", -w),
    }
}

pub fn draw(fb: &mut Fb, t: &Text, g: &Game, now: Instant) {
    // 始める前は、実物と同じ待ちの形(1 分針は真上、12 秒針は左向き)
    let hands = match &g.phase {
        Phase::Title | Phase::Setup | Phase::Tune(_) | Phase::Final => angles(-FULL),
        Phase::Run { zero, .. } => {
            let s = secs_from(*zero, now);
            if s < -SHOW {
                // 早送り: 真上から、始める位置まで
                let k = ((s + SHOW + WIND_UP) / WIND_UP).clamp(0.0, 1.0);
                angles(-FULL + (FULL - SHOW) * k * k * (3.0 - 2.0 * k))
            } else {
                angles(s)
            }
        }
        Phase::Result(d) => angles(d.secs),
    };
    draw_clock(fb, t, hands);
    match &g.phase {
        Phase::Title => {
            let rows = ["モーターの癖を読み、", "0秒ちょうどにラインを", "通過するよう握ります。", "早い=F  1秒超=L", "練習2本 → 本番5走", "3走目の前に整備できます", "F・Lは0点、2本で失格"];
            for (i, l) in rows.iter().enumerate() {
                t.draw(fb, PX, 16.0 + i as f32 * 16.0, l, 13.0, if i == 4 { HI } else { FG });
            }
            if let Some(b) = g.best {
                t.draw(fb, PX, 131.0, &format!("最高 {b}点 {}", class(b)), 14.0, HI);
            }
        }
        Phase::Setup => draw_setup(fb, t, g),
        Phase::Tune(to) => draw_tune(fb, t, g, *to),
        Phase::Run { zero, drive } => draw_run(fb, t, g, drive, secs_from(*zero, now)),
        Phase::Result(d) => draw_result(fb, t, g, d),
        Phase::Final => draw_final(fb, t, g),
    }
}

fn run_label(g: &Game) -> String {
    if g.run < PRACTICE { format!("練習{}/{PRACTICE}", g.run + 1) } else { format!("本番{}/{HEATS}", g.run - PRACTICE + 1) }
}

/// モーターの番号と、出足・伸びの 5 段階。
fn draw_motor(fb: &mut Fb, t: &Text, m: &Motor, tuned: bool) {
    t.draw(fb, PX, 34.0, &format!("モーター{}号機", m.no), 13.0, FG);
    if tuned {
        t.draw_right(fb, 318.0, 35.0, "整備済", 12.0, HI);
    }
    for (y, name, v) in [(51.0, "出足", m.start), (67.0, "伸び", m.top)] {
        t.draw(fb, PX, y, name, 13.0, FG);
        for i in 0..5 {
            fb.rect(PX as i32 + 34 + i * 17, y as i32 + 5, 14, 9, if (i as u32) < v { GREEN } else { BAR });
        }
    }
}

/// 整備の選択。選んだときの出足・伸びと、握る時刻の目安の変化を見せる。
fn draw_tune(fb: &mut Fb, t: &Text, g: &Game, to: i32) {
    let Some((old, new)) = g.motor.and_then(|m| Some((m, m.tuned(to)?))) else { return };
    t.draw(fb, PX, 15.0, "整備(1度だけ)", 15.0, HI);
    t.draw_right(fb, 318.0, 17.0, &format!("計{}", g.total()), 13.0, FG);
    draw_motor(fb, t, &new, false);
    for (i, name) in ["出足寄り", "そのまま", "伸び寄り"].into_iter().enumerate() {
        let (x, v) = (PX as i32 + i as i32 * 52, i as i32 - 1);
        fb.rect(x, 87, 50, 18, if v == to { SEL } else { BAR });
        // もう動かせない向きは、名前を出さない
        let name = if old.tuned(v).is_some() { name } else { "―" };
        t.draw(fb, x as f32 + (50.0 - t.width(name, 11.5)) / 2.0, 88.0, name, 11.5, if v == to { HI } else { FG });
    }
    if to == 0 {
        t.draw(fb, PX, 112.0, "握る時刻は変わりません", 13.0, FG);
        return;
    }
    for (i, md) in [Mode::Slow, Mode::Dash].into_iter().enumerate() {
        t.draw(fb, PX, 110.0 + i as f32 * 17.0, &format!("{} {}", md.name(), grip_change(&old, &new, md)), 13.0, FG);
    }
}

/// 整備の前と比べた、握る時刻の目安。
fn grip_change(old: &Motor, new: &Motor, mode: Mode) -> String {
    let time = |m: &Motor| full_time(m.tau, m.vmax, mode.dist());
    let d = time(new) - time(old);
    format!("{:.2}秒{}握る", d.abs(), if d > 0.0 { "早く" } else { "遅く" })
}

fn draw_setup(fb: &mut Fb, t: &Text, g: &Game) {
    let Some(m) = g.motor else { return };
    let x = t.draw(fb, PX, 15.0, &run_label(g), 15.0, HI);
    boat_badge(fb, t, x as i32 + 8, 19, g.boat as u32 + 1, 15);
    if g.run >= PRACTICE {
        t.draw_right(fb, 318.0, 17.0, &format!("計{}", g.total()), 13.0, FG);
    }
    draw_motor(fb, t, &m, g.tuned);
    t.draw(fb, PX, 83.0, &wind_label(g.wind), 13.0, GUIDE_BLUE);
    for (i, md) in [Mode::Slow, Mode::Dash].into_iter().enumerate() {
        let x = PX as i32 + i as i32 * 78;
        fb.rect(x, 102, 75, 18, if md == g.mode { SEL } else { BAR });
        t.draw(fb, x as f32 + 3.0, 102.0, &format!("{}{:.0}m", md.name(), md.dist()), if md == Mode::Dash { 10.5 } else { 12.0 }, if md == g.mode { HI } else { DIM });
    }
    let std = Motor::new(0, 3);
    let s = format!("標準は{:.1}秒前に握る", full_time(std.tau, std.vmax, g.mode.dist()));
    t.draw(fb, PX, 120.0, &s, 13.0, FG);
    let (s, c) = match g.learned[g.mode as usize] {
        Some((v, w)) if g.stale[g.mode as usize] => (format!("整備前{v:.2}秒({})", wind_label(w)), ORANGE),
        Some((v, w)) => (format!("実測{v:.2}秒({})", wind_label(w)), HI),
        None => (if g.run < PRACTICE { "実測なし(練習で測る)" } else { "実測なし" }.into(), DIM),
    };
    t.draw(fb, PX, 136.0, &s, 12.0, c);
}

/// 6 艇ぶんの水面。自分の艇の行を明るくする。
fn draw_water(fb: &mut Fb, y0: i32, mine: usize, secs: f64) {
    board::water(fb, PX as i32, y0, LANE * 6, secs as f32);
    for y in 0..LANE {
        for x in PX as i32..320 {
            fb.blend(x, y0 + LANE * mine as i32 + y, rgb(150, 205, 230), 0.32);
        }
    }
}

fn draw_run(fb: &mut Fb, t: &Text, g: &Game, drive: &Drive, now: f64) {
    let left = PX as i32;
    t.draw(fb, PX, 16.0, &format!("{} {}", run_label(g), g.mode.name()), 13.0, FG);
    let w = match g.wind {
        0 => "無風".to_string(),
        1.. => format!("追{}m", g.wind),
        _ => format!("向{}m", -g.wind),
    };
    t.draw_right(fb, 318.0, 17.0, &w, 12.0, GUIDE_BLUE);
    let y0 = 48;
    draw_water(fb, y0, g.boat, now + SHOW + WIND_UP);
    // 実際の水面と同じ、ラインの 85m 手前と 45m 手前の目印
    for m in [85, 45] {
        let x = LINE - (m as f64 * PER_M) as i32;
        (0..LANE * 6).step_by(6).for_each(|dy| fb.rect(x, y0 + dy, 1, 3, HI));
        t.draw(fb, x as f32 - 8.0, 32.0, &format!("{m}m"), 11.0, HI);
    }
    fb.rect(LINE, y0, 2, LANE * 6, FG);
    let std = Motor::new(0, 3);
    for j in 0..6 {
        let y = y0 + j as i32 * LANE;
        // 相手は、内の 3 艇がスロー、外の 3 艇がダッシュ。標準のモーターで、決まった ST になるように握る
        let (d, x, v) = if j == g.boat {
            let (x, v) = drive.at(now);
            (g.mode.dist(), x, if drive.log.is_empty() { 0.0 } else { v })
        } else {
            let d = if j < 3 { Mode::Slow } else { Mode::Dash }.dist();
            let grip = g.others[j] as f64 / 100.0 - full_time(std.tau, std.vmax, d);
            let (x, v) = Drive { tau: std.tau, vmax: std.vmax, log: vec![(grip, true)] }.at(now);
            (d, x, if now > grip { v } else { 0.0 })
        };
        let nose = LINE - ((d - x) * PER_M).round() as i32;
        board::keep_left(fb, left as usize, |fb| board::boat_to(fb, nose.min(345) as f32, y as f32 + 6.5, j, (v * 1.3) as f32));
    }
    let (x, v) = drive.at(now);
    let v = if drive.log.is_empty() { 0.0 } else { v };
    let (msg, c) = match (drive.log.is_empty(), drive.on()) {
        (true, _) => ("待機中".to_string(), FG),
        (_, true) => (format!("全速  あと{:.0}m", (g.mode.dist() - x).max(0.0)), HI),
        _ => (format!("放し中 あと{:.0}m", (g.mode.dist() - x).max(0.0)), ORANGE),
    };
    t.draw(fb, PX, 126.0, &msg, 13.0, c);
    fb.rect(left, 145, 154, 6, BAR);
    fb.rect(left, 145, (v / 23.0 * 154.0).min(154.0) as i32, 6, if drive.on() { GREEN } else { ORANGE });
}

fn draw_result(fb: &mut Fb, t: &Text, g: &Game, d: &Done) {
    let c = match d.st {
        St::Flying(_) => RED,
        St::Late => ORANGE,
        _ => HI,
    };
    let x = t.draw(fb, PX, 12.0, &d.st.label(), 26.0, c);
    t.draw(fb, x + 6.0, 15.0, d.st.verdict(), 13.0, c);
    if let Some(r) = g.rank(d.st) {
        t.draw(fb, x + 6.0, 29.0, &format!("6艇中{r}番手"), 12.0, FG);
    }
    draw_slit(fb, t, g, d.st);
    let s = match d.grip {
        Some(v) if d.lets == 0 => format!("{v:.2}秒前に握り 放しなし"),
        Some(v) => format!("{v:.2}秒前に握り 放し{}回", d.lets),
        None => "握らないまま1秒を過ぎた".into(),
    };
    t.draw(fb, PX, 124.0, &s, 12.0, FOOT);
    let (a, b) = d.pts;
    let s = if g.run < PRACTICE { format!("練習 ST{a}+速度{b}={}点", a + b) } else { format!("ST{a}+速度{b}={}点 計{}", a + b, g.total()) };
    let size = (12.0 * 156.0 / t.width(&s, 12.0)).min(12.0);
    t.draw(fb, PX, 138.0, &s, size, HI);
}

/// スリット写真のように、6 艇のスタートの位置を並べる。0.01 秒を 2 画素にする(線を越えた側はフライング)。
fn draw_slit(fb: &mut Fb, t: &Text, g: &Game, me: St) {
    let left = PX as i32;
    let y0 = 46;
    draw_water(fb, y0, g.boat, 0.0);
    fb.rect(LINE, y0, 1, LANE * 6, FG);
    for j in 0..6 {
        let y = y0 + j as i32 * LANE;
        let mine = j == g.boat;
        let st = if mine { me } else { St::Ok(g.others[j]) };
        let c = match st {
            St::Flying(_) => rgb(255, 120, 110),
            _ if mine => HI,
            _ => FG,
        };
        t.draw(fb, left as f32 + 2.0, y as f32 - 2.0, &st.label(), 12.0, c);
        match st {
            St::Ok(v) => board::boat_to(fb, (LINE - (v as i32 * 2).min(66)) as f32, y as f32 + 6.5, j, 16.0),
            St::Flying(v) => board::boat_to(fb, (LINE + v.min(9) as i32 * 2) as f32, y as f32 + 6.5, j, 16.0),
            St::Late => {}
        }
    }
}

fn draw_final(fb: &mut Fb, t: &Text, g: &Game) {
    let total = g.total();
    let x = t.draw(fb, PX, 12.0, &format!("{total}点"), 26.0, HI);
    let (word, c) = if g.disqualified() { ("失格", RED) } else { (class(total), HI) };
    t.draw(fb, x + 6.0, 21.0, word, 17.0, c);
    for (i, d) in g.heats.iter().enumerate() {
        let y = 46.0 + i as f32 * 15.0;
        t.draw(fb, PX, y, &format!("{}走", i + 1), 13.0, FG);
        t.draw(fb, PX + 34.0, y, &d.st.label(), 13.0, if matches!(d.st, St::Ok(_)) { FG } else { RED });
        t.draw_right(fb, 300.0, y, &format!("{}点", d.pts.0 + d.pts.1), 13.0, FG);
    }
    let s = if g.disqualified() { "F・L 合わせて2本で失格" } else if g.new_best { "最高点を更新しました" } else { "" };
    t.draw(fb, PX, 121.0, s, 13.0, ORANGE);
    if let Some(b) = g.best {
        t.draw(fb, PX, 137.0, &format!("最高 {b}点"), 13.0, FOOT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_is_judged_like_the_real_rule() {
        assert_eq!(St::from_secs(0.0), St::Ok(0));
        assert_eq!(St::from_secs(0.079), St::Ok(7));
        assert_eq!(St::from_secs(1.0), St::Ok(100));
        assert_eq!(St::from_secs(1.001), St::Late);
        assert_eq!(St::from_secs(-0.0001), St::Flying(1));
        assert_eq!(St::from_secs(-0.021), St::Flying(3));
        assert_eq!((St::Ok(7).label(), St::Flying(1).label(), St::Ok(100).label()), (".07".into(), "F.01".into(), "1.00".into()));
    }

    #[test]
    fn the_hands_move_like_the_real_clock() {
        assert_eq!(angles(-60.0), (0.0, 270.0), "待ち: 1 分針は真上、12 秒針は左向き");
        assert_eq!(angles(-20.0), (240.0, 270.0), "12 秒針は、まだ動かない");
        assert_eq!(angles(-15.0), (270.0, 270.0), "15 秒前に重なる");
        assert_eq!(angles(-10.0).1, 60.0, "10 秒前は「10」の向き");
        assert_eq!(angles(-5.0).1, 210.0, "5 秒前は「5」の向き");
        assert_eq!(angles(0.0), (0.0, 0.0));
    }

    #[test]
    fn letting_go_delays_the_boat_and_lowers_its_speed() {
        let m = Motor::new(1, 3);
        let full = Drive { tau: m.tau, vmax: m.vmax, log: vec![(-7.0, true)] };
        let eased = Drive { log: vec![(-7.0, true), (-3.0, false), (-2.7, true)], ..full.clone() };
        let (a, b) = (full.cross(100.0, 5.0).unwrap(), eased.cross(100.0, 5.0).unwrap());
        assert!(b > a + 0.1, "{a} {b}");
        assert!(eased.at(b).1 < full.at(a).1);
        assert!((full.at(a).0 - 100.0).abs() < 1e-6);
        assert_eq!(full.cross(100.0, a - 0.01), None);
    }

    /// 期待点(ねらう ST を最善に選ぶ)。針の読みのずれ 0.06 秒と、走る時間の 0.6% の見込み違いを仮定する。
    fn expected(m: Motor, mode: Mode) -> f64 {
        let time = full_time(m.tau, m.vmax, mode.dist());
        let v = Drive { tau: m.tau, vmax: m.vmax, log: vec![(0.0, true)] }.at(time).1;
        let sd = (0.06f64.powi(2) + (time * 0.006).powi(2)).sqrt();
        (0..50)
            .map(|aim| {
                let (mut s, mut w) = (0.0, 0.0);
                for i in -40..=40 {
                    let z = i as f64 / 10.0;
                    let p = (-z * z / 2.0).exp();
                    let (a, b) = points(St::from_secs(aim as f64 / 100.0 + sd * z), v);
                    s += p * (a + b) as f64;
                    w += p;
                }
                s / w
            })
            .fold(0.0, f64::max)
    }

    #[test]
    fn slow_and_dash_are_balanced_and_no_motor_is_a_bad_draw() {
        let e: Vec<(f64, f64)> = (1..=5).map(|s| (expected(Motor::new(1, s), Mode::Slow), expected(Motor::new(1, s), Mode::Dash))).collect();
        assert!(e[0].1 > e[0].0 + 1.0, "伸び型はダッシュが有利: {e:?}");
        assert!(e[4].0 > e[4].1 + 1.0, "出足型はスローが有利: {e:?}");
        assert!((e[2].0 - e[2].1).abs() < 2.5, "標準型はほぼ互角: {e:?}");
        let best: Vec<f64> = e.iter().map(|x| x.0.max(x.1)).collect();
        let (lo, hi) = (best.iter().cloned().fold(1e9, f64::min), best.iter().cloned().fold(0.0, f64::max));
        assert!(hi - lo < 3.0, "どのモーターでも、最善の期待点はほぼ同じ: {best:?}");
    }

    /// 1 本走る。`st` でラインを通過するように握る。
    fn play(g: &mut Game, t0: Instant, st: f64) {
        g.press(t0);
        g.release(t0 + Duration::from_millis(80));
        let Phase::Run { zero, drive } = &g.phase else { panic!("出走していない") };
        let (zero, need) = (*zero, full_time(drive.tau, drive.vmax, g.mode.dist()));
        g.press(zero - Duration::from_secs_f64(need - st));
        g.tick(zero - Duration::from_secs_f64(0.5));
        g.tick(zero + Duration::from_secs_f64(1.2));
    }

    #[test]
    fn two_practices_then_five_heats_and_the_best_total_is_kept() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut g = Game { rng: 7, ..Default::default() };
        g.press(t0);
        g.choose(true);
        play(&mut g, t0, -0.05);
        assert!(g.heats.is_empty(), "練習のフライングは数えない");
        assert!(matches!(g.phase, Phase::Result(Done { st: St::Flying(_), .. })));
        assert!(g.learned[1].is_some() && g.learned[0].is_none());
        g.press(t0);
        g.choose(false);
        play(&mut g, t0, 0.105);
        g.press(t0);
        for i in 0..HEATS {
            assert_eq!(run_label(&g), format!("本番{}/5", i + 1));
            play(&mut g, t0, 0.105);
            let Phase::Result(d) = &g.phase else { panic!() };
            assert_eq!((d.st, d.pts.0, d.lets), (St::Ok(10), 80, 0));
            g.press(t0);
            assert_eq!(matches!(g.phase, Phase::Tune(_)), i + 1 == TUNE_AFTER, "整備は 3 走目の前だけ");
            if i + 1 == TUNE_AFTER {
                g.press(t0);
            }
        }
        assert!(matches!(g.phase, Phase::Final));
        assert!(g.new_best && g.best == Some(g.total()) && g.total() > 400);
    }

    #[test]
    fn the_engine_sound_follows_the_lever() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut g = Game { rng: 3, ..Default::default() };
        assert!(g.sound(t0).is_none());
        g.press(t0);
        assert!(g.sound(t0).is_none(), "モーターを見ている間は鳴らさない");
        g.press(t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        let idle = g.sound(at(5000)).unwrap().0;
        g.press(at(8000));
        let (a, b) = (g.sound(at(8100)).unwrap().0, g.sound(at(12000)).unwrap().0);
        g.release(at(12000));
        let off = g.sound(at(12100)).unwrap().0;
        assert!(idle < a && a < b && off < a, "{idle} {a} {b} {off}");
    }

    #[test]
    fn slow_rides_boats_1_to_3_and_dash_4_to_6() {
        let t0 = Instant::now() + Duration::from_secs(100);
        for seed in 1..30 {
            let mut g = Game { rng: seed, ..Default::default() };
            g.press(t0);
            for _ in 0..PRACTICE + 1 {
                let first = g.boat;
                g.choose(true);
                assert!((3..6).contains(&g.boat));
                g.choose(false);
                assert!(g.boat < 3 && g.boat == first % 3, "選び直しても、元の艇に戻る");
                g.choose(true);
                play(&mut g, t0, 0.1);
                g.press(t0);
                assert!((3..6).contains(&g.boat), "次の走も、選んだ助走に合う艇");
            }
        }
    }

    #[test]
    fn two_fouls_disqualify_and_leaving_counts_as_late() {
        let t0 = Instant::now() + Duration::from_secs(100);
        // 本番の 2 本の反則の組み合わせ: フライング、出遅れ、途中で画面を離れる
        let flying = |g: &mut Game| play(g, t0, -0.03);
        let late = |g: &mut Game| play(g, t0, 1.1);
        let quit = |g: &mut Game| {
            g.press(t0);
            g.leave();
        };
        let fouls: [(&dyn Fn(&mut Game), &dyn Fn(&mut Game)); 4] = [(&flying, &flying), (&flying, &late), (&late, &quit), (&quit, &flying)];
        for (a, b) in fouls {
            let mut g = Game { rng: 9, ..Default::default() };
            g.press(t0);
            for _ in 0..PRACTICE {
                late(&mut g); // 練習の反則は数えない
                g.press(t0);
            }
            a(&mut g);
            g.press(t0);
            assert!(!g.disqualified() && matches!(g.phase, Phase::Setup), "1 本では続けられる");
            play(&mut g, t0, 0.105);
            g.press(t0);
            g.press(t0); // 整備は、そのまま
            b(&mut g);
            g.press(t0);
            assert!(matches!(g.phase, Phase::Final));
            assert!(g.disqualified() && g.heats.len() == 3 && g.total() > 0);
            assert!(g.best.is_none() && !g.new_best_unsaved, "失格は、最高点に残さない");
        }
    }

    #[test]
    fn tuning_moves_the_motor_one_step_and_keeps_its_character() {
        let t0 = Instant::now() + Duration::from_secs(100);
        for start in 1..=5 {
            for to in [-1, 0, 1] {
                let mut m = Motor::new(20, start);
                (m.tau, m.vmax) = (m.tau + 0.04, m.vmax - 0.05); // 個体差
                let mut g = Game { rng: 5, motor: Some(m), phase: Phase::Tune(0), run: PRACTICE + TUNE_AFTER, learned: [Some((7.0, 0)), None], ..Default::default() };
                if to != 0 {
                    g.choose(to > 0);
                    g.choose(to > 0); // 2 度押しても、1 段階まで
                }
                g.press(t0);
                let n = g.motor.unwrap();
                let want = start as i32 - to;
                let moved = to != 0 && (1..=5).contains(&want);
                assert_eq!(n.start, if moved { want as u32 } else { start });
                assert_eq!((n.no, n.start + n.top), (20, 6));
                let std = Motor::new(20, n.start);
                assert!((n.tau - std.tau - 0.04).abs() < 1e-9 && (n.vmax - std.vmax + 0.05).abs() < 1e-9, "個体差は残る");
                assert_eq!((g.tuned, g.stale), (moved, [moved; 2]));
                assert!(matches!(g.phase, Phase::Setup));
                // 整備のあとに測り直すと、「整備前」ではなくなる
                g.choose(false);
                play(&mut g, t0, 0.1);
                assert_eq!(g.stale, [false, moved]);
            }
        }
        let (a, b) = (Motor::new(1, 3), Motor::new(1, 3).tuned(-1).unwrap());
        assert!(grip_change(&a, &b, Mode::Slow).ends_with("遅く握る"), "出足がよくなると、スローは短い時間で着く");
    }

    /// 端末なしで画面を描く(通常は実行しない)。KYOTEI_FONT と KYOTEI_PREVIEW_DIR が要る。
    #[test]
    #[ignore]
    fn preview_start_game() {
        let t = Text::load_from(&std::env::var("KYOTEI_FONT").unwrap()).unwrap();
        let out = std::env::var("KYOTEI_PREVIEW_DIR").unwrap();
        let now = Instant::now();
        let m = Motor::new(37, 2);
        let done = |st, secs, lets| Done { st, secs, pts: points(st, 21.4), grip: Some(10.41), lets };
        let mk = |phase, run| Game {
            phase, run, rng: 1, motor: Some(m), mode: Mode::Dash, wind: -4, boat: 4, others: [12, 15, 9, 18, 21, 14], learned: [None, Some((10.52, 3))],
            heats: vec![done(St::Ok(11), 0.11, 0), done(St::Flying(2), -0.02, 0), done(St::Ok(8), 0.08, 1)], best: Some(431), new_best: false, new_best_unsaved: false, stale: [false, run >= 4], tuned: run >= 4,
        };
        let drive = Drive { tau: m.tau, vmax: m.vmax, log: vec![(-10.4, true)] };
        for (name, g) in [
            ("idle", mk(Phase::Title, 0)),
            ("run18", mk(Phase::Setup, 3)),
            ("tuned", mk(Phase::Setup, 4)),
            ("tune0", mk(Phase::Tune(0), 4)),
            ("tune1", mk(Phase::Tune(1), 4)),
            ("tune2", mk(Phase::Tune(-1), 4)),
            ("tune3", Game { motor: Some(Motor::new(37, 1)), ..mk(Phase::Tune(0), 4) }),
            ("run", mk(Phase::Run { zero: now + Duration::from_millis(2600), drive }, 4)),
            ("ok", mk(Phase::Result(done(St::Ok(11), 0.11, 1)), 4)),
            ("fly", mk(Phase::Result(done(St::Flying(4), -0.04, 0)), 1)),
            ("late", mk(Phase::Final, 6)),
            ("dq", Game { heats: vec![done(St::Ok(11), 0.11, 0), done(St::Flying(2), -0.02, 0), done(St::Flying(5), -0.05, 0)], ..mk(Phase::Final, 5) }),
        ] {
            let mut fb = Fb { file: std::fs::File::open("/dev/null").unwrap(), w: 320, h: 170, stride: 320, buf: vec![0; 320 * 170] };
            draw(&mut fb, &t, &g, now);
            t.draw(&mut fb, 2.0, 154.0, g.hint(), 13.0, FOOT);
            let raw: Vec<u8> = fb.buf.iter().flat_map(|p| p.to_le_bytes()).collect();
            std::fs::write(format!("{out}/start_{name}.raw"), raw).unwrap();
        }
    }
}
