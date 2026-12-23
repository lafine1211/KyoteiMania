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
    /// 1着になった艇のコース別の決まり手の割合(KIM の並び)。
    #[serde(default)]
    pub kimarite: std::collections::HashMap<String, std::collections::HashMap<String, f64>>,
    /// 1着のコース → 決まり手(と、全体の "all")→ (2着のコース、3着のコース)の割合(6x6)。
    #[serde(default)]
    pub accident: Accident,
    #[serde(default)]
    pub kim_order: std::collections::HashMap<String, std::collections::HashMap<String, Vec<Vec<f64>>>>,
}

/// 事故(フライング F、落水・転覆・失格などの S、出遅れ L)の割合。1 艇 1 レースあたり。枠ごと(waku)と、平均 ST の帯ごとの倍率(st)。
#[derive(Deserialize, Clone, Debug, Default)]
pub struct AccKind {
    #[serde(default)]
    pub waku: Vec<f64>,
    #[serde(default)]
    pub st: Vec<f64>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Accident {
    #[serde(default)]
    pub st_edges: Vec<f64>,
    #[serde(default, rename = "F")]
    pub f: AccKind,
    #[serde(default, rename = "S")]
    pub s: AccKind,
    #[serde(default, rename = "L")]
    pub l: AccKind,
}

/// 決まり手の並び。
pub const KIM: [&str; 6] = ["逃げ", "差し", "まくり", "まくり差し", "抜き", "恵まれ"];

/// 1M・2M・ゴールの並びを作るときの、実力の効かせ方。1M・2M は、スタートとコースの得点に実力を足す割合。
const MIX: [f64; 3] = [0.70, 0.9, 1.0];

/// 2M の順位に、向正面の直線の伸びを効かせる重み(向正面は長く、伸びた艇は前に出る)。
const STRAIGHT_W: f64 = 1.5;

/// 最も多い展開(1M で先頭の艇、1着の艇、決まり手)と、そのときの 1M・2M の並び。
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub leader: usize,
    pub winner: usize,
    /// KIM の添字
    pub kim: usize,
    /// その展開になる割合
    pub prob: f64,
    pub order1m: [usize; 6],
    pub order2m: [usize; 6],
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
    /// 欠場の艇(直前情報のページに載っていない艇)。シミュレーションでは、いないものとして扱う。
    pub absent: [bool; 6],
}

impl Input {
    /// 前日の予想(進入は枠なり、ST は引く)。
    pub fn pre_day(nw: [f64; 6], lw: [f64; 6], motor2: [f64; 6], boat2: [f64; 6], avg_st: [f64; 6]) -> Input {
        Input { nw, lw, motor2, boat2, avg_st, course: [1, 2, 3, 4, 5, 6], st: [None; 6], et: [None; 6], tilt: [None; 6], wind: None, wave: None, absent: [false; 6] }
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
    /// 各場面の順位の、およそ 10%・90% の位置(1〜6。場面と同じ並びで 0 = 1M)
    pub rank_lo: [[f64; 6]; 3],
    pub rank_hi: [[f64; 6]; 3],
    /// 1M で先頭の艇が 1着にならない割合
    pub pass_rate: f64,
    /// 直線の伸びの得点(大きいほど伸びる)
    pub straight: [f64; 6],
    /// 120 通りの 3連単の確率(model::perms() と同じ並び。補正なし)
    pub tri: Vec<f64>,
    /// 決まり手ごとの割合(KIM の並び)
    pub kim_p: [f64; 6],
    /// (先頭の艇, 1着の艇) ごとの割合(1着の確率の補正に合わせた重み)。
    pub pair_w: [[f64; 6]; 6],
    pub scene: Scene,
    pub direct: bool,
    /// 直前版の予想の展開(dev.rs)。呼ぶ側が入れたときは、決まり手の割合と「もし」の割合・2着・3着にこれを使う。
    pub dev: Option<crate::dev::Dev>,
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
pub fn perms() -> &'static Vec<[usize; 3]> {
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
    let mut motor = [0.0f64; 6]; // モーターの得点(直線の伸びの手がかり)
    let mut et_t = [0.0f64; 6]; // 展示タイムの得点(直線の伸び)
    for i in 0..6 {
        let c = inp.course[i].clamp(1, 6) - 1;
        let (course, ab) = if direct { (p.score.course[c], &p.score.ability) } else { (p.score_base.course[c], &p.score_base.ability) };
        ability[i] = ab[0] * inp.nw[i] + ab[1] * inp.lw[i] + ab[2] * inp.motor2[i] / 10.0 + ab[3] * inp.boat2[i] / 10.0;
        motor[i] = ab[2] * inp.motor2[i] / 10.0;
        base[i] = course;
        if direct {
            if let Some(e) = et_eff[i] {
                let d = (em - e) * 10.0;
                et_t[i] = p.score.exhibition_time[0] * d + if c == 0 { p.score.exhibition_time[1] * d } else { 0.0 };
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
    // 欠場の艇は、いないものとして、どの場面でも最後尾にする(得点を極端に低くして、確率はほぼ 0)
    for i in 0..6 {
        if inp.absent[i] {
            base[i] = -60.0;
            ability[i] = 0.0;
            motor[i] = -60.0;
            et_t[i] = -60.0;
        }
    }
    // 直線の伸び: 展示タイムが分かればそれ、なければモーター
    let straight: [f64; 6] = std::array::from_fn(|i| if inp.absent[i] { -60.0 } else if direct && et_eff[i].is_some() { et_t[i] } else { motor[i] });
    let (slope, st_ref) = if direct { (p.score.st_slope, p.score.st_ref) } else { (p.score_base.st_slope, p.score_base.st_ref) };

    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (inp.course.iter().fold(7u64, |a, &c| a * 7 + c as u64)));
    let mut out = Output { direct, straight, tri: vec![0.0; PERMS], ..Default::default() };
    let mut st_samples: [Vec<f64>; 6] = Default::default();
    let perm = perms();
    let mut rank_sum = [[0.0f64; 6]; 3];
    let mut rank_cnt = [[[0u32; 6]; 6]; 3];
    let mut pair_cnt = [[0u32; 6]; 6];
    let mut pair_rank = [[[[0.0f64; 6]; 2]; 6]; 6];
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
            s[i] = s1[i] + ability[i] + et_t[i];
        }
        // 着順の確率(厳密)
        let mx = s.iter().cloned().fold(f64::MIN, f64::max);
        let e: Vec<f64> = s.iter().map(|x| (x - mx).exp()).collect();
        let z: f64 = e.iter().sum();
        for (pi, &[a, b, c]) in perm.iter().enumerate() {
            let pr = e[a] / z * e[b] / (z - e[a]) * e[c] / (z - e[a] - e[b]);
            out.tri[pi] += pr;
            out.win[a] += pr;
            out.top3[a] += pr;
            out.top3[b] += pr;
            out.top3[c] += pr;
        }
        // 1M・2M・ゴールの並び(同じ乱数の揺れを使う)
        let g: [f64; 6] = std::array::from_fn(|_| rng.gumbel());
        let mut orders = [[0usize; 6]; 3];
        for (stage, mix) in MIX.iter().copied().enumerate() {
            let mut idx = [0usize, 1, 2, 3, 4, 5];
            // 1M: スタートとコースとターンの腕。2M: 向正面の直線の伸び(展示タイム、なければモーター)が順位を決める。ゴール: すべて
            let z: [f64; 6] = std::array::from_fn(|i| match stage {
                0 => s1[i] + mix * (ability[i] - motor[i]) + g[i],
                1 => s1[i] + mix * (ability[i] - motor[i]) + STRAIGHT_W * straight[i] + g[i],
                _ => s[i] + g[i],
            });
            idx.sort_by(|&a, &b| z[b].partial_cmp(&z[a]).unwrap_or(std::cmp::Ordering::Equal));
            for (pos, &boat) in idx.iter().enumerate() {
                rank_sum[stage][boat] += (pos + 1) as f64;
                rank_cnt[stage][boat][pos] += 1;
                if stage == 0 && pos == 0 {
                    out.lead1m[boat] += 1.0;
                }
            }
            orders[stage] = idx;
        }
        let (l, w) = (orders[0][0], orders[2][0]);
        pair_cnt[l][w] += 1;
        for st in 0..2 {
            for (pos, &boat) in orders[st].iter().enumerate() {
                pair_rank[l][w][st][boat] += (pos + 1) as f64;
            }
        }
    }
    let n = draws as f64;
    out.tri.iter_mut().for_each(|x| *x /= n);
    for i in 0..6 {
        out.win[i] /= n;
        out.top3[i] /= n;
        out.lead1m[i] /= n;
        for st in 0..3 {
            out.rank[st][i] = rank_sum[st][i] / n;
            let q = |frac: f64| -> f64 {
                let mut acc = 0.0;
                for pos in 0..6 {
                    acc += rank_cnt[st][i][pos] as f64 / n;
                    if acc >= frac {
                        return (pos + 1) as f64;
                    }
                }
                6.0
            };
            out.rank_lo[st][i] = q(0.1);
            out.rank_hi[st][i] = q(0.9);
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
    // 展開(先頭の艇 × 1着の艇)ごとの割合。1着の確率は補正したものに合わせて、重みを掛ける
    let mut raw_w = [0.0f64; 6];
    for l in 0..6 {
        for w in 0..6 {
            raw_w[w] += pair_cnt[l][w] as f64 / n;
        }
    }
    let mut weight = [[0.0f64; 6]; 6];
    let (mut bl, mut bw) = (0, 0);
    for l in 0..6 {
        for w in 0..6 {
            weight[l][w] = if raw_w[w] > 0.0 { pair_cnt[l][w] as f64 / n * out.win[w] / raw_w[w] } else { 0.0 };
            if weight[l][w] > weight[bl][bw] {
                (bl, bw) = (l, w);
            }
        }
    }
    let kim_of = |l: usize, w: usize| -> [f64; 6] {
        let tab = p.kimarite.get(&inp.course[w].clamp(1, 6).to_string());
        let get = |k: usize| tab.and_then(|t| t.get(KIM[k])).copied().unwrap_or(0.0);
        let ks: &[usize] = if l == w { &[0, 1, 2, 3] } else { &[4, 5] };
        let tot: f64 = ks.iter().map(|&k| get(k)).sum();
        let mut r = [0.0; 6];
        if tot > 0.0 {
            for &k in ks {
                r[k] = get(k) / tot;
            }
        } else {
            r[if l == w { 0 } else { 4 }] = 1.0;
        }
        r
    };
    for l in 0..6 {
        for w in 0..6 {
            if l != w {
                out.pass_rate += weight[l][w];
            }
            let r = kim_of(l, w);
            for k in 0..6 {
                out.kim_p[k] += weight[l][w] * r[k];
            }
        }
    }
    let sorted = |st: usize| -> [usize; 6] {
        let mut o = [0usize, 1, 2, 3, 4, 5];
        o.sort_by(|&a, &b| pair_rank[bl][bw][st][a].partial_cmp(&pair_rank[bl][bw][st][b]).unwrap_or(std::cmp::Ordering::Equal));
        o
    };
    // その展開で最も多い決まり手(逃げ・差し・まくり・まくり差し。先頭の艇が抜かれたときは抜き)
    let r = kim_of(bl, bw);
    let kim = (0..6).max_by(|&a, &b| r[a].partial_cmp(&r[b]).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0);
    out.pair_w = weight;
    out.scene = Scene { leader: bl, winner: bw, kim, prob: weight[bl][bw], order1m: sorted(0), order2m: sorted(1) };
    out
}

/// 「もし」の 1 本: ある艇が、ある決まり手で 1着になったとき。
#[derive(Clone, Debug)]
pub struct Branch {
    pub winner: usize,
    /// KIM の添字(恵まれは抜きに含める)
    pub kim: usize,
    /// その展開になる割合
    pub prob: f64,
    /// そのとき 2着・3着に来やすい艇(艇, 割合)の上位 3 つ
    pub second: Vec<(usize, f64)>,
    pub third: Vec<(usize, f64)>,
    /// そのときの 3連単の上位 3 つ(perms() の添字, その展開が起きたときの割合)
    pub combos: Vec<(usize, f64)>,
}

/// 展開の分かれ方(1着の艇 × 決まり手)ごとの割合と、そのときの 2着・3着の偏りを出す。
/// `o.dev`(直前版の予想の展開)があれば、展開の割合と、その展開の 2着・3着の割合はそれを使う。
/// ないときは、`base`(3連単 120 通りの確率。モデルのもの、なければ展開自身のもの)に、
/// 決まり手ごとのコースの偏り(過去の結果の割合 ÷ そのコースの全体の割合)だけを掛ける。
#[allow(clippy::needless_range_loop)]
pub fn branches(inp: &Input, o: &Output, base: &[f64]) -> Vec<Branch> {
    let p = params();
    let mut prob = [[0.0f64; 5]; 6];
    for w in 0..6 {
        if let Some(dv) = o.dev.as_ref() {
            prob[w] = dv.p[w];
            continue;
        }
        let tab = p.kimarite.get(&inp.course[w].clamp(1, 6).to_string());
        let get = |k: usize| tab.and_then(|t| t.get(KIM[k])).copied().unwrap_or(0.0);
        let tot: f64 = (0..4).map(get).sum();
        for l in 0..6 {
            let wt = o.pair_w[l][w];
            if l == w {
                for k in 0..4 {
                    prob[w][k] += wt * if tot > 0.0 { get(k) / tot } else if k == 0 { 1.0 } else { 0.0 };
                }
            } else {
                prob[w][4] += wt;
            }
        }
    }
    let mut out = Vec::new();
    let perm = perms();
    for w in 0..6 {
        let cw = inp.course[w].clamp(1, 6).to_string();
        let Some(tabs) = p.kim_order.get(&cw) else { continue };
        let Some(avg) = tabs.get("all") else { continue };
        for k in 0..5 {
            if prob[w][k] < 0.002 {
                continue;
            }
            let mut v: Vec<(usize, f64)> = Vec::new();
            if let Some(dv) = o.dev.as_ref() {
                // 直前版の予想の展開があれば、その展開の 2着・3着の割合
                let a = dv.after(w, k);
                for (i, c) in perm.iter().enumerate() {
                    if c[0] == w && a[c[1]][c[2]] > 0.0 {
                        v.push((i, a[c[1]][c[2]]));
                    }
                }
            } else {
                let Some(mat) = tabs.get(KIM[k]) else { continue };
                for (i, c) in perm.iter().enumerate() {
                    if c[0] != w {
                        continue;
                    }
                    let (cs, ct) = (inp.course[c[1]].clamp(1, 6) - 1, inp.course[c[2]].clamp(1, 6) - 1);
                    let ratio = mat[cs][ct] / avg[cs][ct].max(1e-6);
                    v.push((i, base[i].max(1e-12) * ratio));
                }
            }
            let z: f64 = v.iter().map(|x| x.1).sum();
            if z <= 0.0 {
                continue;
            }
            for x in v.iter_mut() {
                x.1 /= z;
            }
            let mut sec = [0.0f64; 6];
            let mut thi = [0.0f64; 6];
            for &(i, c) in &v {
                sec[perm[i][1]] += c;
                thi[perm[i][2]] += c;
            }
            let top3 = |a: &[f64; 6]| -> Vec<(usize, f64)> {
                let mut r: Vec<(usize, f64)> = (0..6).map(|j| (j, a[j])).filter(|x| x.1 > 0.0).collect();
                r.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                r.truncate(3);
                r
            };
            v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            v.truncate(3);
            out.push(Branch { winner: w, kim: k, prob: prob[w][k], second: top3(&sec), third: top3(&thi), combos: v });
        }
    }
    out.sort_by(|a, b| b.prob.partial_cmp(&a.prob).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// 画面に出す「もし」を選ぶ(最大 4 本)。いちばん多い展開と、外の艇(4〜6コース)が 1着になる展開(まくりとまくり差しなど、同じ艇の別の決まり手も)を先に、
/// 残りは、ほかの艇が 1着になる展開の上位。割合の大きい順に並べる。
pub fn pick_branches(inp: &Input, all: &[Branch]) -> Vec<Branch> {
    let Some(first) = all.first() else { return vec![] };
    let mut v = vec![first.clone()];
    let outer = |b: &Branch| inp.course[b.winner] >= 4;
    for b in all.iter().skip(1).filter(|b| b.winner != first.winner && outer(b) && b.prob >= 0.01).take(2) {
        v.push(b.clone());
    }
    for b in all.iter().skip(1).filter(|b| b.winner != first.winner && !outer(b) && b.prob >= 0.01) {
        if v.len() >= 4 {
            break;
        }
        v.push(b.clone());
    }
    v.sort_by(|a, b| b.prob.partial_cmp(&a.prob).unwrap_or(std::cmp::Ordering::Equal));
    v
}

/// 艇ごとの事故の割合。f = フライング(舟券は返還)、s = 落水・転覆・失格・出遅れなど(舟券ははずれ。出遅れだけは返還)。
#[derive(Clone, Copy, Debug, Default)]
pub struct BoatRisk {
    pub f: f64,
    pub s: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Risk {
    pub boats: [BoatRisk; 6],
    /// フライングが 1 艇でもある、事故が 1 艇でもある、どちらかがある割合
    pub any_f: f64,
    pub any_s: f64,
    pub any: f64,
}

/// 事故の起きる割合(2023-12〜2026-11 の結果から。平均 ST が速い艇ほどフライングが多く、遅い艇ほど落水などが多い)。
pub fn risk(inp: &Input) -> Risk {
    let a = &params().accident;
    let mut r = Risk::default();
    let (mut nf, mut ns) = (1.0f64, 1.0f64);
    for j in 0..6 {
        let bin = a.st_edges.iter().filter(|&&e| inp.avg_st[j] >= e).count();
        let at = |k: &AccKind, w: usize| -> f64 { k.waku.get(w).copied().unwrap_or(0.0) };
        let mul = |k: &AccKind| -> f64 { k.st.get(bin).copied().unwrap_or(1.0) };
        let (f, s) = if inp.absent[j] { (0.0, 0.0) } else { (at(&a.f, j) * mul(&a.f), at(&a.s, j) * mul(&a.s) + at(&a.l, j)) };
        r.boats[j] = BoatRisk { f, s };
        nf *= 1.0 - f;
        ns *= 1.0 - s;
    }
    r.any_f = 1.0 - nf;
    r.any_s = 1.0 - ns;
    r.any = 1.0 - nf * ns;
    r
}

/// ある艇が脱落したとき(残りの艇だけで争うとき)の、1着の確率の上位 2 つ。
pub fn win_without(o: &Output, j: usize) -> Vec<(usize, f64)> {
    let rest = (1.0 - o.win[j]).max(1e-9);
    let mut v: Vec<(usize, f64)> = (0..6).filter(|&i| i != j).map(|i| (i, o.win[i] / rest)).collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    v.truncate(2);
    v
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
    /// 直前情報のページに載っていない艇(欠場)の、0 から数えた番号。
    pub missing: Vec<usize>,
    /// 直前の予想に使う、チルト以外の整備と風向(チルトは `tilt`)。
    pub more: crate::model::DirectMore,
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
        // 欠場の艇は、直前の予想を使わないときも、いないものとして扱う
        if let Some(d) = d {
            for &j in &d.missing {
                if j < 6 {
                    i.absent[j] = true;
                }
            }
        }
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
    fn rank_spread_is_ordered() {
        let o = simulate(&even());
        for st in 0..3 {
            for i in 0..6 {
                assert!(o.rank_lo[st][i] <= o.rank[st][i] + 1e-9 && o.rank[st][i] <= o.rank_hi[st][i] + 1e-9);
            }
        }
    }

    #[test]
    fn scene_and_kimarite() {
        let o = simulate(&even());
        assert!((o.kim_p.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert_eq!(o.scene.leader, o.scene.order1m[0]);
        assert!(o.scene.prob > 0.0 && o.scene.prob <= 1.0);
        // 同じ実力なら、イン(1コース)が逃げる展開が最も多い
        assert_eq!(KIM[o.scene.kim], "逃げ");
        println!("pass_rate {:.3} kim {:?} scene {:?}", o.pass_rate, o.kim_p, o.scene);
    }

    #[test]
    #[ignore]
    fn calibrate_mix() {
        let mut r = Rng(12345);
        let mut gauss = |m: f64, sd: f64| m + sd * (-2.0 * r.unit().ln()).sqrt() * (6.283185307 * r.unit()).cos();
        let (mut tot, mut n, mut win1) = (0.0, 0.0, 0.0);
        for _ in 0..300 {
            let nw: [f64; 6] = std::array::from_fn(|_| gauss(5.2, 1.3).max(2.0));
            let lw: [f64; 6] = std::array::from_fn(|_| gauss(5.2, 1.3).max(2.0));
            let m2: [f64; 6] = std::array::from_fn(|_| gauss(33.0, 8.0).max(10.0));
            let b2: [f64; 6] = std::array::from_fn(|_| gauss(33.0, 8.0).max(10.0));
            let a: [f64; 6] = std::array::from_fn(|_| gauss(0.165, 0.02));
            let o = simulate(&Input::pre_day(nw, lw, m2, b2, a));
            tot += o.pass_rate;
            win1 += o.kim_p[0];
            n += 1.0;
        }
        println!("MIX {:?} pass {:.3} nige {:.3}", MIX, tot / n, win1 / n);
    }

    #[test]
    fn branches_cover_the_race() {
        let o = simulate(&even());
        let all = branches(&even(), &o, &o.tri);
        // 割合は、すべての (1着の艇 × 決まり手) を足して、ほぼ 1(0.2% 未満の枝を除く)
        let sum: f64 = all.iter().map(|b| b.prob).sum();
        assert!(sum > 0.97 && sum < 1.0001, "{sum}");
        let b = &all[0];
        assert_eq!(b.winner, 0);
        assert_eq!(KIM[b.kim], "逃げ");
        assert_eq!(b.combos.len(), 3);
        let c: f64 = b.second.iter().map(|x| x.1).sum();
        assert!(c > 0.5 && c <= 1.0001);
        // 外の艇の展開(まくりなど)は、決まり手ごとの 2着の偏りで、外の隣の艇が連れて来る
        let picked = pick_branches(&even(), &all);
        assert!(picked.len() >= 2 && picked.iter().any(|b| even().course[b.winner] >= 4));
    }

    #[test]
    fn accidents_are_rare_and_ordered() {
        let r = risk(&even());
        assert!(r.any > 0.02 && r.any < 0.2, "{}", r.any);
        assert!(r.any >= r.any_f && r.any >= r.any_s);
        // 1号艇はフライングが多く、外の艇は落水などが多い(過去の結果のとおり)
        assert!(r.boats[0].f > r.boats[1].f);
        assert!(r.boats[0].s < r.boats[5].s);
        // 平均 ST が速い艇ほど、フライングが多い
        let mut fast = even();
        fast.avg_st[2] = 0.11;
        assert!(risk(&fast).boats[2].f > r.boats[2].f);
        let o = simulate(&even());
        let w = win_without(&o, 0);
        assert_eq!(w.len(), 2);
        assert!(w[0].1 > o.win[w[0].0]); // 1号艇が抜けると、残りの艇の割合は上がる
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

    #[test]
    fn an_absent_boat_is_left_out_of_the_race() {
        let mut inp = even();
        inp.absent[4] = true;
        let o = simulate(&inp);
        assert!(o.win[4] < 1e-6 && o.top3[4] < 1e-6, "欠場の艇は勝たず、3着以内にも入らない");
        assert!((o.win.iter().sum::<f64>() - 1.0).abs() < 1e-6);
        assert!((o.top3.iter().sum::<f64>() - 3.0).abs() < 1e-6);
        for st in 0..3 {
            assert_eq!(o.order(st)[5], 4, "どの場面でも最後尾");
        }
        let r = risk(&inp);
        assert_eq!((r.boats[4].f, r.boats[4].s), (0.0, 0.0));
        // 残りの艇は、欠場の艇がいないぶん、ほかの艇の確率が上がる
        let all = simulate(&even());
        assert!(o.win[0] > all.win[0]);
    }
}
