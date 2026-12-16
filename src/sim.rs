//! 展開シミュレータ。予想のモデル(model.rs)とは独立で、係数は model/sim_params.json だけから読む。
//!
//! 艇ごとの得点 = コースの有利さ + 実力(全国・当地の勝率、モーター・ボートの2連率)
//! + 展示タイム + 風・波 × コース + スタートの速さ + チルト(ターン)。
//!
//! スタートのタイミングは、入力があればそれを使い、なければ選手のスタートの癖(平均ST)から引く。
//! 得点から着順を、プラケット・ルースの形で出す。1M・2M の並びは、実力を弱めた得点で同じ乱数から作る推定。

use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize, Clone, Debug)]
pub struct Score {
    pub course: [f64; 6],
    pub ability: [f64; 4],
    #[serde(default)]
    pub exhibition_time: [f64; 2],
    #[serde(default)]
    pub wind_x_course: [f64; 6],
    #[serde(default)]
    pub wave_x_course: [f64; 6],
    pub st_slope: [f64; 6],
    pub st_ref: f64,
}

#[derive(Deserialize, Clone, Debug)]
pub struct StModel {
    pub intercept: f64,
    pub slope_avg_st: f64,
    pub resid_quantiles: Vec<f64>,
}

#[derive(Deserialize, Clone, Debug)]
#[allow(dead_code)]
pub struct Entry {
    pub waku_nari_rate_by_lane: [f64; 6],
}

#[derive(Deserialize, Clone, Debug)]
pub struct TiltStart {
    pub st_seconds_inner_1_3: f64,
    pub st_seconds_outer_4_6: f64,
}
#[derive(Deserialize, Clone, Debug)]
pub struct TiltStraight {
    pub exhibition_time_seconds: f64,
}
#[derive(Deserialize, Clone, Debug)]
pub struct TiltTurn {
    pub coef: f64,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Tilt {
    pub start: TiltStart,
    pub straight: TiltStraight,
    pub turn: TiltTurn,
}

/// 勝率の補正。p' ∝ p^a × exp(d[コース])。前日(枠なり+STを引く)と、直前(展示のあと)で別。
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Cal {
    #[serde(default)]
    pub pre: Vec<f64>,
    #[serde(default)]
    pub direct: Vec<f64>,
}

#[derive(Deserialize, Clone, Debug)]
#[allow(dead_code)]
pub struct SimParams {
    pub version: String,
    pub score: Score,
    pub score_base: ScoreBase,
    pub entry: Entry,
    pub st_model: std::collections::HashMap<String, StModel>,
    pub tilt: Tilt,
    #[serde(default)]
    pub calibration: Cal,
}

#[derive(Deserialize, Clone, Debug)]
pub struct ScoreBase {
    pub course: [f64; 6],
    pub ability: [f64; 4],
    pub st_slope: [f64; 6],
    pub st_ref: f64,
}

pub fn params() -> &'static SimParams {
    static P: OnceLock<SimParams> = OnceLock::new();
    P.get_or_init(|| serde_json::from_str(include_str!("../model/sim_params.json")).expect("model/sim_params.json"))
}

/// 1 レースぶんの入力。配列の添字は枠番(0..6 = 1〜6号艇)。
#[derive(Clone, Debug)]
pub struct Input {
    pub nw: [f64; 6],
    pub lw: [f64; 6],
    pub motor2: [f64; 6],
    pub boat2: [f64; 6],
    pub avg_st: [f64; 6],
    /// 進入。その枠の艇が入るコース(1〜6、重ならない)。
    pub course: [usize; 6],
    /// スタートのタイミング(秒)。入力か分かっているときだけ。
    pub st: [Option<f64>; 6],
    /// 展示タイム・チルト・風(m)・波(cm)。直前情報があるときだけ。
    pub et: [Option<f64>; 6],
    pub tilt: [Option<f64>; 6],
    pub wind: Option<f64>,
    pub wave: Option<f64>,
}

impl Input {
    /// 前日の予想(進入は枠なり、ST は引く)。
    pub fn pre_day(nw: [f64; 6], lw: [f64; 6], motor2: [f64; 6], boat2: [f64; 6], avg_st: [f64; 6]) -> Input {
        Input { nw, lw, motor2, boat2, avg_st, course: [1, 2, 3, 4, 5, 6], st: [None; 6], et: [None; 6], tilt: [None; 6], wind: None, wave: None }
    }
    /// 展示のあとの情報(展示タイム、チルト、風、波)があるか。
    pub fn has_direct(&self) -> bool {
        self.et.iter().any(|x| x.is_some()) || self.tilt.iter().any(|x| x.is_some()) || self.wind.is_some() || self.wave.is_some()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Output {
    /// 1着になる確率(補正あり)・3着以内に入る確率
    pub win: [f64; 6],
    pub top3: [f64; 6],
    /// スタートのタイミングの平均と、およそ 10%/90% の幅(入力があれば、その値で幅 0)
    pub st: [f64; 6],
    pub st_lo: [f64; 6],
    pub st_hi: [f64; 6],
    /// 1M・2M・ゴールでの平均順位(1〜6)と、1M で先頭になる確率
    pub rank: [[f64; 6]; 3],
    pub lead1m: [f64; 6],
    pub direct: bool,
}

impl Output {
    /// 平均順位の小さい順の枠(段 0 = 1M, 1 = 2M, 2 = ゴール)
    pub fn order(&self, stage: usize) -> [usize; 6] {
        let mut o = [0, 1, 2, 3, 4, 5];
        o.sort_by(|&a, &b| self.rank[stage][a].partial_cmp(&self.rank[stage][b]).unwrap_or(std::cmp::Ordering::Equal));
        o
    }
}

/// 同じ入力は同じ結果になる乱数(xorshift64*)。
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn unit(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn gumbel(&mut self) -> f64 {
        -(-self.unit().ln()).ln()
    }
}

const PERMS: usize = 120;
fn perms() -> &'static Vec<[usize; 3]> {
    static P: OnceLock<Vec<[usize; 3]>> = OnceLock::new();
    P.get_or_init(|| {
        let mut v = Vec::with_capacity(PERMS);
        for a in 0..6 {
            for b in 0..6 {
                for c in 0..6 {
                    if a != b && b != c && a != c {
                        v.push([a, b, c]);
                    }
                }
            }
        }
        v
    })
}

/// ST の平均を、チルトでずらす量(秒)。外のコースだけ効く(内は誤差の範囲)。
fn tilt_st_shift(p: &SimParams, course: usize, rel_tilt: f64) -> f64 {
    let k = if course <= 3 { p.tilt.start.st_seconds_inner_1_3 } else { p.tilt.start.st_seconds_outer_4_6 };
    k * rel_tilt / 0.5
}

pub const DRAWS: usize = 160;

pub fn simulate(inp: &Input) -> Output {
    simulate_with(params(), inp, DRAWS)
}

#[allow(clippy::needless_range_loop)]
pub fn simulate_with(p: &SimParams, inp: &Input, draws: usize) -> Output {
    let direct = inp.has_direct();
    // チルトは、レースの平均からの差で使う
    let tl: Vec<f64> = inp.tilt.iter().flatten().copied().collect();
    let tmean = if tl.is_empty() { 0.0 } else { tl.iter().sum::<f64>() / tl.len() as f64 };
    let rel_tilt: [f64; 6] = std::array::from_fn(|i| inp.tilt[i].map(|t| t - tmean).unwrap_or(0.0));
    // 展示タイム: 分かる艇はそのまま。チルトだけ分かる艇は、チルトから直線の伸びを推す。
    let known: Vec<f64> = inp.et.iter().flatten().copied().collect();
    let emean = if known.is_empty() { None } else { Some(known.iter().sum::<f64>() / known.len() as f64) };
    let et_eff: [Option<f64>; 6] = std::array::from_fn(|i| match (inp.et[i], emean) {
        (Some(e), _) => Some(e),
        (None, Some(m)) if inp.tilt[i].is_some() => Some(m + p.tilt.straight.exhibition_time_seconds * rel_tilt[i] / 0.5),
        _ => None,
    });
    let em_all: Vec<f64> = et_eff.iter().flatten().copied().collect();
    let em = if em_all.is_empty() { 0.0 } else { em_all.iter().sum::<f64>() / em_all.len() as f64 };

    // ST を引かない部分の得点(ability_part は 2M・ゴールで効かせる実力)
    let mut base = [0.0f64; 6];
    let mut ability = [0.0f64; 6];
    for i in 0..6 {
        let c = inp.course[i].clamp(1, 6) - 1;
        let (course, ab) = if direct { (p.score.course[c], &p.score.ability) } else { (p.score_base.course[c], &p.score_base.ability) };
        ability[i] = ab[0] * inp.nw[i] + ab[1] * inp.lw[i] + ab[2] * inp.motor2[i] / 10.0 + ab[3] * inp.boat2[i] / 10.0;
        base[i] = course;
        if direct {
            if let Some(e) = et_eff[i] {
                let d = (em - e) * 10.0;
                base[i] += p.score.exhibition_time[0] * d + if c == 0 { p.score.exhibition_time[1] * d } else { 0.0 };
            }
            if let Some(w) = inp.wind {
                base[i] += p.score.wind_x_course[c] * w / 5.0;
            }
            if let Some(w) = inp.wave {
                base[i] += p.score.wave_x_course[c] * w / 10.0;
            }
            // ターンへのチルトの効き
            base[i] += p.tilt.turn.coef * rel_tilt[i] / 0.5;
        }
    }
    let (slope, st_ref) = if direct { (p.score.st_slope, p.score.st_ref) } else { (p.score_base.st_slope, p.score_base.st_ref) };

    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (inp.course.iter().fold(7u64, |a, &c| a * 7 + c as u64)));
    let mut out = Output { direct, ..Default::default() };
    let mut st_samples: [Vec<f64>; 6] = Default::default();
    let perm = perms();
    let mut rank_sum = [[0.0f64; 6]; 3];
    for _ in 0..draws {
        // ST
        let mut st = [0.0f64; 6];
        for i in 0..6 {
            let c = inp.course[i].clamp(1, 6);
            st[i] = match inp.st[i] {
                Some(v) => v,
                None => {
                    let m = &p.st_model[&c.to_string()];
                    let q = &m.resid_quantiles;
                    let r = q[(rng.next() % q.len() as u64) as usize];
                    let shift = if inp.tilt[i].is_some() { tilt_st_shift(p, c, rel_tilt[i]) } else { 0.0 };
                    (m.intercept + m.slope_avg_st * inp.avg_st[i] + r + shift).clamp(-0.05, 0.6)
                }
            };
            st_samples[i].push(st[i]);
        }
        // 得点
        let mut s = [0.0f64; 6];
        let mut s1 = [0.0f64; 6]; // 1M: 実力を入れない
        for i in 0..6 {
            let c = inp.course[i].clamp(1, 6) - 1;
            let stt = slope[c] * (st_ref - st[i]) * 10.0;
            s1[i] = base[i] + stt;
            s[i] = s1[i] + ability[i];
        }
        // 着順の確率(厳密)
        let mx = s.iter().cloned().fold(f64::MIN, f64::max);
        let e: Vec<f64> = s.iter().map(|x| (x - mx).exp()).collect();
        let z: f64 = e.iter().sum();
        for &[a, b, c] in perm.iter() {
            let pr = e[a] / z * e[b] / (z - e[a]) * e[c] / (z - e[a] - e[b]);
            out.win[a] += pr;
            out.top3[a] += pr;
            out.top3[b] += pr;
            out.top3[c] += pr;
        }
        // 1M・2M・ゴールの並び(同じ乱数の揺れを使う)
        let g: [f64; 6] = std::array::from_fn(|_| rng.gumbel());
        for (stage, mix) in [(0usize, 0.0), (1, 0.5), (2, 1.0)] {
            let mut idx = [0usize, 1, 2, 3, 4, 5];
            let z: [f64; 6] = std::array::from_fn(|i| s1[i] + mix * ability[i] + g[i]);
            idx.sort_by(|&a, &b| z[b].partial_cmp(&z[a]).unwrap_or(std::cmp::Ordering::Equal));
            for (pos, &boat) in idx.iter().enumerate() {
                rank_sum[stage][boat] += (pos + 1) as f64;
                if stage == 0 && pos == 0 {
                    out.lead1m[boat] += 1.0;
                }
            }
        }
    }
    let n = draws as f64;
    for i in 0..6 {
        out.win[i] /= n;
        out.top3[i] /= n;
        out.lead1m[i] /= n;
        for st in 0..3 {
            out.rank[st][i] = rank_sum[st][i] / n;
        }
        let mut v = std::mem::take(&mut st_samples[i]);
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        out.st[i] = v.iter().sum::<f64>() / n;
        out.st_lo[i] = v[(v.len() as f64 * 0.1) as usize];
        out.st_hi[i] = v[((v.len() as f64 * 0.9) as usize).min(v.len() - 1)];
    }
    // 補正(係数があるときだけ)
    let cal = if direct { &p.calibration.direct } else { &p.calibration.pre };
    if cal.len() == 7 {
        let sc: Vec<f64> = (0..6).map(|i| cal[0] * out.win[i].max(1e-9).ln() + cal[inp.course[i].clamp(1, 6)]).collect();
        let mx = sc.iter().cloned().fold(f64::MIN, f64::max);
        let e: Vec<f64> = sc.iter().map(|x| (x - mx).exp()).collect();
        let z: f64 = e.iter().sum();
        for i in 0..6 {
            out.win[i] = e[i] / z;
        }
    }
    out
}

/// 展示のあとの情報(直前情報のページから)。
#[derive(Clone, Debug, Default)]
pub struct Direct {
    pub et: [Option<f64>; 6],
    pub tilt: [Option<f64>; 6],
    pub wind: Option<f64>,
    pub wave: Option<f64>,
    /// 展示で並んだコース(6 艇ぶん揃って、重ならないときだけ)
    pub course: Option<[usize; 6]>,
}

/// 数字で打ち込んでいるスタートのタイミング(百分の一秒)。F を押すとフライング(負)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Typing {
    pub flying: bool,
    pub digits: String,
}

impl Typing {
    pub fn value(&self) -> Option<f64> {
        if self.digits.is_empty() {
            return None;
        }
        let v = self.digits.parse::<f64>().ok()? / 100.0;
        Some(if self.flying { -v } else { v })
    }
    pub fn label(&self) -> String {
        format!("{}.{:_<2}", if self.flying { "F" } else { "" }, self.digits)
    }
}

/// 画面ひとつぶんの状態。入力がなければ前日の予想、入力(進入・ST)はそれを上書きする。
#[derive(Clone, Debug)]
pub struct Session {
    pub base: Input,
    pub course: [usize; 6],
    pub st: [Option<f64>; 6],
    pub entry_touched: bool,
    pub use_direct: bool,
    pub sel: usize,
    /// 0 = スタート, 1 = 1M, 2 = 2M, 3 = ゴール
    pub stage: usize,
    pub typing: Option<Typing>,
}

impl Session {
    pub fn new(base: Input) -> Session {
        Session { course: base.course, base, st: [None; 6], entry_touched: false, use_direct: true, sel: 0, stage: 0, typing: None }
    }
    /// 選んだ艇のコースを、内(delta = -1)か外(+1)へ。そのコースにいた艇と入れ替わる(重ならない)。
    pub fn move_course(&mut self, delta: i32, d: Option<&Direct>) {
        let shown = self.effective_course(if self.use_direct { d } else { None });
        let cur = shown[self.sel] as i32;
        let want = cur + delta;
        if !(1..=6).contains(&want) {
            return;
        }
        let mut c = shown;
        if let Some(other) = (0..6).find(|&i| c[i] as i32 == want) {
            c[other] = cur as usize;
        }
        c[self.sel] = want as usize;
        self.course = c;
        self.entry_touched = true;
    }
    /// 入力した進入があればそれ、なければ展示で並んだコース、それもなければ枠なり。
    pub fn effective_course(&self, d: Option<&Direct>) -> [usize; 6] {
        if self.entry_touched {
            self.course
        } else {
            d.and_then(|d| d.course).unwrap_or(self.course)
        }
    }
    pub fn start_typing(&mut self) {
        self.typing = Some(Typing::default());
    }
    pub fn type_digit(&mut self, d: u32) {
        if let Some(t) = self.typing.as_mut() {
            if t.digits.len() < 2 {
                t.digits.push(char::from_digit(d, 10).unwrap_or('0'));
            }
        }
    }
    pub fn toggle_flying(&mut self) {
        if let Some(t) = self.typing.as_mut() {
            t.flying = !t.flying;
        }
    }
    /// 打ち込みを確定する。何も打っていなければ、その艇の入力を消す(前日の予想に戻る)。
    pub fn confirm_typing(&mut self) {
        if let Some(t) = self.typing.take() {
            self.st[self.sel] = t.value().map(|v| v.clamp(-0.5, 0.5));
        }
    }
    pub fn reset(&mut self) {
        self.course = self.base.course;
        self.entry_touched = false;
        self.st = [None; 6];
        self.typing = None;
    }
    pub fn edited(&self) -> bool {
        self.entry_touched || self.st.iter().any(|x| x.is_some())
    }
    pub fn input(&self, d: Option<&Direct>) -> Input {
        let mut i = self.base.clone();
        i.course = self.effective_course(if self.use_direct { d } else { None });
        i.st = self.st;
        if self.use_direct {
            if let Some(d) = d {
                i.et = d.et;
                i.tilt = d.tilt;
                i.wind = d.wind;
                i.wave = d.wave;
            }
        }
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn even() -> Input {
        Input::pre_day([5.0; 6], [5.0; 6], [35.0; 6], [35.0; 6], [0.16; 6])
    }

    #[test]
    fn probabilities_are_proper() {
        let o = simulate(&even());
        assert!((o.win.iter().sum::<f64>() - 1.0).abs() < 1e-6);
        assert!((o.top3.iter().sum::<f64>() - 3.0).abs() < 1e-6);
        assert!((o.lead1m.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        // 同じ実力なら、イン(1コース)が一番
        assert!(o.win[0] > o.win[5]);
    }

    #[test]
    fn deterministic() {
        let a = simulate(&even());
        let b = simulate(&even());
        assert_eq!(a.win, b.win);
    }

    #[test]
    fn typed_start_moves_the_result() {
        let a = simulate(&even());
        let mut i = even();
        i.st[3] = Some(0.05); // 4号艇が、とても良いスタート
        let b = simulate(&i);
        assert!(b.win[3] > a.win[3]);
        assert!((b.st[3] - 0.05).abs() < 1e-9);
        assert!((b.st_lo[3] - b.st_hi[3]).abs() < 1e-12);
        let mut i = even();
        i.st[0] = Some(0.35); // 1号艇が、大きな遅れ
        assert!(simulate(&i).win[0] < a.win[0]);
    }

    #[test]
    fn entry_change_moves_the_result() {
        let mut i = even();
        i.nw[5] = 7.5; // 6号艇が強い
        let waku = simulate(&i);
        i.course = [2, 3, 4, 5, 6, 1]; // 6号艇がインに入る
        let moved = simulate(&i);
        assert!(moved.win[5] > waku.win[5]);
        assert_eq!(moved.order(2)[0], 5);
    }

    #[test]
    fn direct_info_is_used() {
        let a = simulate(&even());
        let mut i = even();
        i.et = [Some(6.80), Some(6.80), Some(6.80), Some(6.80), Some(6.80), Some(6.60)];
        i.wind = Some(3.0);
        i.wave = Some(3.0);
        let b = simulate(&i);
        assert!(b.direct && !a.direct);
        assert!(b.win[5] > a.win[5]); // 展示タイムの良い 6 号艇
    }

    #[test]
    fn tilt_acts_by_scene() {
        // チルトだけ分かる: 外のコースはスタートが少し速く、直線も伸びる
        let mut i = even();
        i.et = [Some(6.80); 6];
        i.tilt = [Some(0.0), Some(0.0), Some(0.0), Some(0.0), Some(0.0), Some(1.5)];
        let o = simulate(&i);
        let mut j = i.clone();
        j.tilt[5] = Some(0.0);
        let q = simulate(&j);
        assert!(o.st[5] < q.st[5]);
    }

    #[test]
    fn typing_and_entry_edit() {
        let mut s = Session::new(even());
        s.sel = 2;
        s.start_typing();
        s.type_digit(1);
        s.type_digit(2);
        s.type_digit(9); // 3 桁目は無視
        s.confirm_typing();
        assert!((s.st[2].unwrap() - 0.12).abs() < 1e-9);
        s.start_typing();
        s.toggle_flying();
        s.type_digit(3);
        s.confirm_typing();
        assert!((s.st[2].unwrap() + 0.03).abs() < 1e-9);
        s.start_typing();
        s.confirm_typing(); // 空で確定 = 入力を消す
        assert!(s.st[2].is_none());
        // 3 号艇を 1 コースへ(内へ 2 回)。重ならない。
        s.sel = 2;
        s.move_course(-1, None);
        s.move_course(-1, None);
        let c = s.input(None).course;
        assert_eq!(c[2], 1);
        let mut sorted = c;
        sorted.sort();
        assert_eq!(sorted, [1, 2, 3, 4, 5, 6]);
        assert!(s.edited());
        s.reset();
        assert_eq!(s.input(None).course, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn direct_entry_unless_touched() {
        let mut s = Session::new(even());
        let d = Direct { course: Some([2, 1, 3, 4, 5, 6]), ..Default::default() };
        assert_eq!(s.input(Some(&d)).course, [2, 1, 3, 4, 5, 6]);
        s.sel = 0;
        s.move_course(1, Some(&d));
        assert_eq!(s.input(Some(&d)).course, [3, 1, 2, 4, 5, 6]); // 展示では 1 号艇が 2 コース。外へ動かすと 3 コースの艇と入れ替わる
    }
}
