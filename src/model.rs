//! Previous-day trifecta model: stage-wise conditional logits for 1st, 2nd and 3rd place.
use crate::data::{Race, Racer, Table};
use serde::Deserialize;
use std::collections::HashMap;

pub const NF: usize = 85;
/// 展示のあとに分かる特徴の数(展示タイム、風と波、進入)。直前版の重みは、NF + NX 個を使う。
pub const NX: usize = 16;
const LANE_W: [f64; 6] = [0.55, 0.14, 0.12, 0.11, 0.05, 0.02];
const LANE_P2: [f64; 6] = [0.72, 0.38, 0.33, 0.30, 0.17, 0.10];

#[allow(dead_code)]
#[derive(Deserialize, Clone)]
pub struct StarStat {
    pub races: u32,
    pub line_hit: f64,
    pub line_roi: f64,
    pub box_hit: f64,
    pub box_roi: f64,
}

#[allow(dead_code)]
#[derive(Deserialize, Clone)]
pub struct Params {
    pub version: String,
    pub train: String,
    pub check: String,
    #[serde(rename = "W")]
    pub w: Vec<Vec<f64>>,
    pub mu: Vec<f64>,
    pub sd: Vec<f64>,
    pub cuts: Vec<f64>,
    /// 3連単 120 通り(perms の順)の「実際の的中 ÷ 予測」の比(確率の補正)。ない、または 120 個でないとき: 補正なし。
    #[serde(default)]
    pub ratio: Vec<f64>,
    pub stars: HashMap<String, HashMap<String, StarStat>>,
    /// レースの種類の読み方。"fixed": 準優勝戦を準優と読む(2026-12-14 から)。空: 前の読み方(優勝と読む)。
    /// 重みは学習したときの読み方で計算する。
    #[serde(default)]
    pub rclass: String,
    /// ★だけに効く、当たりにくい条件の補正(本線の確率を logit でずらす量)。キー: final(優勝戦)、v2(戸田)、v3(江戸川)、wave5(波 5〜9cm)、wave10(波 10cm 以上)。
    #[serde(default)]
    pub star_shift: HashMap<String, f64>,
    /// 厳選の有無による★の補正。厳選のないレースは★を 1 つ下げる。厳選のあるレースは、条件(場、レース番号、レースの種類)ごとに、厳選の過去 3 年の回収率が 88% を超えれば +1、超えなければ −1(買い目が少ない条件は 0)。
    /// 合計が正なら★を 1 つ上げ、負なら 1 つ下げる(★5 と★1 はそのまま)。ただし、当たりにくい条件(star_shift)に当てはまるレースは、上げない。
    /// このあと、外れやすい条件(10R、準優勝戦、一般戦、欠場のあるレース)は、さらに 1 つ下げる。キー: ven、rno、typ。
    #[serde(default)]
    pub pick_vote: HashMap<String, HashMap<String, i32>>,
}

/// 厳選の買い目の確率(補正後)のしきい値。
pub const PICK_TH: f64 = 0.12;

/// 厳選の点数(確率 12% 以上の買い目を、確率の高い順に最大 2 点)。
pub fn pick_count(p: &Prediction) -> usize {
    p.p.iter().filter(|&&v| v >= PICK_TH).count().min(2)
}

/// 厳選の買い目(perms の添字)。確率の高い順に、12% 以上のものを最大 2 点。
pub fn picks(p: &Prediction) -> Vec<usize> {
    let mut v: Vec<usize> = (0..p.p.len()).filter(|&i| p.p[i] >= PICK_TH).collect();
    v.sort_by(|&a, &b| p.p[b].partial_cmp(&p.p[a]).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    v.truncate(2);
    v
}

/// レースの種類(厳選の補正の条件)。優勝戦、準優、特選、予選、一般。
pub fn race_type(name: &str) -> &'static str {
    if name.contains("優勝") && !name.contains('準') {
        "優勝"
    } else if name.contains("準優") {
        "準優"
    } else if name.contains("特選") {
        "特選"
    } else if name.contains("予選") {
        "予選"
    } else {
        "一般"
    }
}

impl Params {
    /// 当たりにくい条件(優勝戦、江戸川、戸田、波の高さ)に当てはまるぶん、本線の確率をずらして★をつけ直す。
    /// 確率や買い目、的中の目安(日の水準)は変えない。波は直前情報があるときだけ(wave が None なら見ない)。
    pub fn restar(&self, p: &mut Prediction, race_name: &str, venue: u32, rno: u32, wave: Option<f64>, scratched: bool) {
        let g = |k: &str| self.star_shift.get(k).copied().unwrap_or(0.0);
        let mut s = 0.0;
        if race_name.contains("優勝") && !race_name.contains('準') {
            s += g("final");
        }
        match venue {
            2 => s += g("v2"),
            3 => s += g("v3"),
            _ => {}
        }
        match wave {
            Some(w) if w >= 10.0 => s += g("wave10"),
            Some(w) if w >= 5.0 => s += g("wave5"),
            _ => {}
        }
        if s != 0.0 {
            let q = p.p_line.clamp(1e-6, 1.0 - 1e-6);
            let shifted = 1.0 / (1.0 + (-((q / (1.0 - q)).ln() + s)).exp());
            p.star = 1 + self.cuts.iter().filter(|&&c| c <= shifted).count() as u8;
        }
        // 厳選のないレースは★を 1 つ下げる(★1 はそのまま)。厳選のあるレースは、条件ごとの票の合計で★を 1 つ上げ下げする
        if !self.pick_vote.is_empty() && !p.p.iter().any(|&v| v >= PICK_TH) {
            p.star = p.star.saturating_sub(1).max(1);
        } else if !self.pick_vote.is_empty() {
            let vote = |dim: &str, key: &str| self.pick_vote.get(dim).and_then(|m| m.get(key)).copied().unwrap_or(0);
            let net = vote("ven", &venue.to_string()) + vote("rno", &rno.to_string()) + vote("typ", race_type(race_name));
            // 当たりにくい条件(★を下げる補正)に当てはまるレースは、★を下げる補正を優先して、票では上げない
            if net > 0 && s == 0.0 {
                p.star = (p.star + 1).min(5);
            } else if net < 0 {
                p.star = p.star.saturating_sub(1).max(1);
            }
        }
        // 外れやすい条件(10R、準優勝戦、一般戦、欠場のあるレース)は、さらに★を 1 つ下げる(★1 はそのまま)。
        // 欠場は、直前情報(結果のファイル)で分かるので、直前の予想だけに効く
        if !self.pick_vote.is_empty() && (rno == 10 || matches!(race_type(race_name), "準優" | "一般") || scratched) {
            p.star = p.star.saturating_sub(1).max(1);
        }
    }

    pub fn rclass_fixed(&self) -> bool {
        self.rclass == "fixed"
    }
}

/// 日の「的中の目安」(その日のレースの本線の的中確率の平均)を、普段と比べるための線。
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub lo: f64,
    pub hi: f64,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct DayRef {
    pub all: Band,
    pub yellow: Band,
}

/// 毎日の表で配られる線。線は、その重みの確率に対するものなので、重みの版(`version`、黄色の★の重みは `version_b1`)を添える。
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct RemoteRef {
    pub version: String,
    pub version_b1: String,
    pub all: Band,
    pub yellow: Band,
}

impl RemoteRef {
    /// このアプリの重みの版と同じときだけ、線を使う(重みが変わったあとに、古い線が残っても使わない)。
    pub fn for_weights(&self, weights: &str, weights_b1: &str) -> Option<DayRef> {
        (self.version == weights && self.version_b1 == weights_b1).then_some(DayRef { all: self.all, yellow: self.yellow })
    }
}

/// 使う線: 表で配られた線(重みの版が同じもの)があればそれ、なければ同梱の線。
pub fn effective_ref(from_table: Option<DayRef>) -> Option<DayRef> {
    from_table.or_else(|| day_ref().copied())
}

/// 全レースと黄色の★の線(同梱。読めなければ None で、比べずに平均だけを出す)。
pub fn day_ref() -> Option<&'static DayRef> {
    static R: std::sync::OnceLock<Option<DayRef>> = std::sync::OnceLock::new();
    R.get_or_init(|| serde_json::from_str(include_str!("../model/day_ref.json")).ok()).as_ref()
}

/// 「高め」「低め」を付ける最小のレース数(検定はこの本数以上の日で行った)。これより少ない一覧は、平均だけを出す。
pub const GUIDE_MIN_RACES: usize = 5;
/// マクロの線を作るのに要る、記録の日数。
pub const GUIDE_MIN_DAYS: usize = 28;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    High,
    Normal,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub mean: f64,
    pub level: Option<Level>,
}

/// 一覧のレースの本線の的中確率(p_line)から、的中の目安。band があれば普段と比べる(上位・下位 2 割の線)。
/// レースが 1 本もなければ None。GUIDE_MIN_RACES 本に満たなければ、比べずに平均だけ。
pub fn guide(p_lines: &[f64], band: Option<Band>) -> Option<Guide> {
    if p_lines.is_empty() {
        return None;
    }
    let mean = p_lines.iter().sum::<f64>() / p_lines.len() as f64;
    let band = band.filter(|_| p_lines.len() >= GUIDE_MIN_RACES);
    let level = band.map(|b| if mean >= b.hi { Level::High } else if mean <= b.lo { Level::Low } else { Level::Normal });
    Some(Guide { mean, level })
}

/// 自分の記録(日ごとの平均)から線を作る。GUIDE_MIN_DAYS 日に満たなければ None。
pub fn band_from_means(means: &[f64]) -> Option<Band> {
    if means.len() < GUIDE_MIN_DAYS {
        return None;
    }
    let mut v = means.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    Some(Band { lo: at(0.2), hi: at(0.8) })
}

pub fn params() -> Params {
    serde_json::from_str(include_str!("../model/params.json")).expect("params.json")
}

/// 直前版の重み(前日までの NF 個に、展示のあとに分かる NX 個を足したもの)。展示タイムがそろった直前情報があるときに使う。
pub fn params_direct() -> &'static Params {
    static P: std::sync::OnceLock<Params> = std::sync::OnceLock::new();
    P.get_or_init(|| serde_json::from_str(include_str!("../model/params-direct.json")).expect("params-direct.json"))
}

/// 展示のあとに分かる特徴(艇ごとに NX 個): 展示タイムの速さ d=(6 艇の平均-自分)×10 と、1号艇だけの d、風÷5 を艇番ごとの列に、波(cm)÷10 を艇番ごとの列に、
/// 進入の動き(コース-枠、変わったか)。展示タイムが 6 艇ぶんそろわない(5 秒未満か 8.5 秒以上を含む)ときは d=0。重みの学習(make_direct.py)と同じ作り方。
pub fn direct_extra(et: &[Option<f64>; 6], wind: Option<f64>, wave: Option<f64>, course: &[usize; 6]) -> [[f64; NX]; 6] {
    let ets: Vec<f64> = et.iter().flatten().copied().collect();
    let ok = ets.len() == 6 && ets.iter().all(|&e| e > 5.0 && e < 8.5);
    let mean = if ok { ets.iter().sum::<f64>() / 6.0 } else { 0.0 };
    let (wind, wave) = (wind.unwrap_or(0.0), wave.unwrap_or(0.0));
    let mut out = [[0.0; NX]; 6];
    for j in 0..6 {
        let d = if ok { (mean - et[j].unwrap_or(mean)) * 10.0 } else { 0.0 };
        out[j][0] = d;
        out[j][1] = if j == 0 { d } else { 0.0 };
        out[j][2 + j] = wind / 5.0;
        out[j][8 + j] = wave / 10.0;
        let c = course[j] as f64;
        out[j][14] = c - (j as f64 + 1.0);
        out[j][15] = if course[j] != j + 1 { 1.0 } else { 0.0 };
    }
    out
}

/// 直前版の予想: 前日までの特徴 `x` に、展示のあとの特徴 `ex` を足して、直前版の重みで出す。黄色の★の判定は、前日の予想のものを使う(呼ぶ側で写す)。
pub fn predict_direct(perms: &[[usize; 3]], x: &[[f64; NF]; 6], ex: &[[f64; NX]; 6]) -> Prediction {
    let pr = params_direct();
    let p = trifecta_with(pr, perms, NF + NX, &|j, k| if k < NF { x[j][k] } else { ex[j][k - NF] });
    select(pr, perms, p, &[])
}

/// The earlier weights (71 features), kept for the yellow star: a race is yellow only when both sets of weights
/// see the same four boats with a large rank distance.
pub fn params_b1() -> &'static Params {
    static P: std::sync::OnceLock<Params> = std::sync::OnceLock::new();
    P.get_or_init(|| serde_json::from_str(include_str!("../model/params-b1.json")).expect("params-b1.json"))
}

/// The 120 ordered trifectas, in itertools.permutations order.
pub fn perms() -> Vec<[usize; 3]> {
    let mut v = vec![];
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
}

/// `fixed`: 準優勝戦 holds 優勝 too, so look for 準優 first (data/tri/build.py RCLASS_FIX in the research code).
/// Without it, the order the weights before 2026-12-14 were trained with (準優勝戦 is read as 優勝).
fn rclass(name: &str, fixed: bool) -> i32 {
    let first: [(&str, i32); 2] = if fixed { [("準優", 1), ("優勝", 0)] } else { [("優勝", 0), ("準優", 1)] };
    for (k, v) in first.into_iter().chain([("ドリーム", 2), ("選抜", 2), ("特選", 2), ("特賞", 2), ("予選", 3)]) {
        if name.contains(k) {
            return v;
        }
    }
    4
}

/// The two readings give different features only for these races.
pub fn rclass_differs(name: &str) -> bool {
    rclass(name, true) != rclass(name, false)
}

#[cfg(test)]
mod rclass_tests {
    use super::*;

    #[test]
    fn semifinals_differ_only_between_the_two_readings() {
        assert_eq!(rclass("準優勝戦", true), 1);
        assert_eq!(rclass("準優勝戦", false), 0);
        assert_eq!(rclass("優勝戦", true), 0);
        assert_eq!(rclass("優勝戦", false), 0);
        assert!(rclass_differs("準優勝戦") && !rclass_differs("予選") && !rclass_differs("優勝戦"));
        // the yellow-star weights are trained with the fixed reading, the prediction weights with the old one
        assert!(params_b1().rclass_fixed());
        assert!(!params().rclass_fixed());
    }
}

fn truthy(x: Option<f64>) -> Option<f64> {
    x.filter(|v| *v != 0.0)
}

/// Feature rows for the six boats (the order the weights were trained with).
/// `table`: grades and counts from days before `ymd` (None: plain meeting, no history).
/// `fixed`: the race-class reading of the weights (Params::rclass_fixed).
pub fn features(race: &Race, fan: &HashMap<u32, Racer>, ymd: &str, table: Option<&Table>, fixed: bool) -> Option<[[f64; NF]; 6]> {
    if !race.complete() {
        return None;
    }
    let boats: Vec<_> = race.boats.iter().map(|b| b.clone().unwrap()).collect();
    let mnw = boats.iter().map(|b| b.nw).sum::<f64>() / 6.0;
    let rc = rclass(&race.name, fixed);
    let empty = Table::default();
    let tb = table.unwrap_or(&empty);
    let gr = tb.grade(ymd, race.venue);
    let top = gr == "SG" || gr == "G1";
    let women = gr == "Lady" || gr == "Venus";
    let rookie = gr == "Rookie";
    let mut rows = [[0.0; NF]; 6];
    let tobans: [u32; 6] = std::array::from_fn(|j| boats[j].toban);
    let form = tb.form(ymd, race.venue, race.day, &tobans);
    let motor2s: [f64; 6] = std::array::from_fn(|j| boats[j].motor2);
    let renewal = tb.renewal_feats(ymd, race.venue, race.venue_zero, &motor2s);
    for (j, v) in boats.iter().enumerate() {
        let q = fan.get(&v.toban);
        let cs = q.and_then(|q| q.courses.as_ref()).map(|c| c[j].clone()).unwrap_or_default();
        let n = cs.n.unwrap_or(0.0);
        let (w1, w2, w3) = (cs.w1.unwrap_or(0.0), cs.w2.unwrap_or(0.0), cs.w3.unwrap_or(0.0));
        let cw = (w1 + 3.0 * LANE_W[j]) / (n + 3.0);
        let c2 = (w1 + w2 + 3.0 * LANE_P2[j]) / (n + 3.0);
        let c3 = (w1 + w2 + w3 + 3.0 * (LANE_P2[j] * 1.4).min(1.0)) / (n + 3.0);
        let st = truthy(cs.st);
        let sr = truthy(cs.srank);
        let ast = q.and_then(|q| q.avg_st);
        let sex2 = q.and_then(|q| q.sex) == Some(2.0);
        let b = |x: bool| if x { 1.0 } else { 0.0 };
        let mut r = Vec::with_capacity(NF);
        for m in 1..6 {
            r.push(b(j == m));
        }
        for g in ["A1", "A2", "B1"] {
            r.push(b(v.grade == g));
        }
        r.extend([v.nw, v.n2 / 10.0, v.lw, v.l2 / 10.0, v.motor2 / 10.0, v.boat2 / 10.0, v.age / 10.0, v.weight / 10.0, b(sex2), v.nw - mnw]);
        r.extend([truthy(ast).unwrap_or(0.16) * 10.0, b(ast.is_none())]);
        r.extend([cw * 10.0, c2 * 10.0, c3 * 10.0, n.min(60.0) / 10.0, st.unwrap_or(0.17) * 10.0, b(st.is_none()), sr.unwrap_or(3.5)]);
        for m in 2..25 {
            r.push(b(j == 0 && race.venue == m));
        }
        for m in 0..4 {
            r.push(b(j == 0 && rc == m));
        }
        r.extend([b(j == 0 && race.rno <= 4), b(j == 0 && race.rno >= 11), b(j == 0) * v.nw, b(j == 0) * cw * 10.0, b(j == 1) * cw * 10.0]);
        let dn = v.nw - mnw;
        r.extend([b(j == 0 && top), b(j == 0 && gr == "G2"), b(j == 0 && gr == "G3"), b(j == 0 && women), b(j == 0 && rookie), b(j == 0 && gr == "Takumi")]);
        r.extend([b(top) * dn, b(women) * dn, b(rookie) * dn]);
        r.extend(tb.affinity(v.toban, race.venue));
        let (ab, abp) = (q.and_then(|q| q.ability), q.and_then(|q| q.ability_prev));
        let fl = q.map(|q| q.flying).unwrap_or(0.0);
        let dab = match (ab, abp) {
            (Some(a), Some(p)) if a != 0.0 && p != 0.0 => a - p,
            _ => 0.0,
        };
        r.extend([ab.unwrap_or(0.0) / 1000.0, dab / 1000.0, fl.min(3.0)]);
        r.extend(form[j]);
        r.extend(renewal[j]);
        r.extend(tb.flying_feats(ymd, v.toban));
        rows[j].copy_from_slice(&r);
    }
    Some(rows)
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct Prediction {
    pub p: Vec<f64>,      // 120 trifectas
    pub top3: [f64; 6],   // P(boat finishes in the top 3)
    pub four: Vec<usize>, // boat indices 0..6
    pub line: Vec<usize>, // combo indices, probability order
    pub p_line: f64,
    pub p_box: f64,
    pub star: u8,
    /// 勝ちやすさ(1着の確率)の上位4艇が4艇と同じで、順位の入れ替わりが大きい。ボックス向きの目安(検証中)。
    pub b1: bool,
    /// 補正する前の、3着以内の確率と1着の確率(4艇の絞れ具合、軸、上位3艇は、これで決める)。
    pub raw_top3: [f64; 6],
    pub raw_w1: [f64; 6],
}

impl Prediction {
    /// 4艇の絞れ具合: (4位と5位の差、4位と下位2艇(5・6位)の平均との差、下位2艇の平均)。3着以内の確率(補正前)の大きい順。
    /// 欠場の艇がいるとき(下位が 2 艇に満たない)は None。
    pub fn spread(&self) -> Option<(f64, f64, f64)> {
        let mut t = self.raw_top3;
        t.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        if t[5] <= 0.0 {
            return None;
        }
        let bot = (t[4] + t[5]) / 2.0;
        Some((t[3] - t[4], t[3] - bot, bot))
    }

    /// 軸: 4艇の中で、1着の確率(補正前)が最も高い艇(0..6)。
    pub fn axis(&self) -> Option<usize> {
        self.four.iter().copied().max_by(|&a, &b| self.raw_w1[a].partial_cmp(&self.raw_w1[b]).unwrap_or(std::cmp::Ordering::Equal).then(b.cmp(&a)))
    }
}

/// 順位の入れ替わりの合計が、この値以上なら b1。
pub const B1_MIN_DIST: u32 = 4;

/// 1着の確率の上位4艇が3着以内の確率の上位4艇と同じか(agree)と、6艇の順位の差の合計(dist)。
/// 順位は確率の大きい順、同じなら艇番の小さい順。
pub fn agreement(perms: &[[usize; 3]], p: &[f64], top3: &[f64; 6]) -> (bool, u32) {
    let mut w1 = [0.0f64; 6];
    for (i, c) in perms.iter().enumerate() {
        w1[c[0]] += p[i];
    }
    let ranks = |v: &[f64; 6]| {
        let mut o: Vec<usize> = (0..6).collect();
        o.sort_by(|&a, &b| v[b].partial_cmp(&v[a]).unwrap().then(a.cmp(&b)));
        let mut r = [0usize; 6];
        for (k, &j) in o.iter().enumerate() {
            r[j] = k;
        }
        r
    };
    let (r1, r3) = (ranks(&w1), ranks(top3));
    let agree = (0..6).all(|j| (r1[j] < 4) == (r3[j] < 4));
    let dist = (0..6).map(|j| r1[j].abs_diff(r3[j]) as u32).sum();
    (agree, dist)
}

/// `x_b1`: the features for the yellow-star weights when they read the race class differently (None: the same as `x`).
pub fn predict(pr: &Params, perms: &[[usize; 3]], x: &[[f64; NF]; 6], x_b1: Option<&[[f64; NF]; 6]>) -> Prediction {
    let mut pred = select(pr, perms, trifecta(pr, perms, x), &[]);
    if pred.b1 {
        let old = trifecta(params_b1(), perms, x_b1.unwrap_or(x));
        let mut top3 = [0.0; 6];
        for (i, c) in perms.iter().enumerate() {
            for &j in c {
                top3[j] += old[i];
            }
        }
        let (agree, dist) = agreement(perms, &old, &top3);
        pred.b1 = agree && dist >= B1_MIN_DIST;
    }
    pred
}

/// The 120 trifecta probabilities. The weights use the first `pr.mu.len()` features.
fn trifecta(pr: &Params, perms: &[[usize; 3]], x: &[[f64; NF]; 6]) -> Vec<f64> {
    trifecta_with(pr, perms, NF, &|j, k| x[j][k])
}

/// 特徴を取り出す関数 `get(艇, 特徴の番号)` から、3連単 120 通りの確率を出す(重みの特徴の数と `nf` の小さいほうを使う)。
#[allow(clippy::needless_range_loop)]
fn trifecta_with(pr: &Params, perms: &[[usize; 3]], nf: usize, get: &dyn Fn(usize, usize) -> f64) -> Vec<f64> {
    let nf = pr.mu.len().min(nf);
    let mut e = [[0.0f64; 6]; 3];
    for (s, es) in e.iter_mut().enumerate() {
        let mut u = [0.0; 6];
        for j in 0..6 {
            u[j] = (0..nf).map(|k| (get(j, k) - pr.mu[k]) / pr.sd[k] * pr.w[s][k]).sum();
        }
        let m = u.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        for (ej, uj) in es.iter_mut().zip(u) {
            *ej = (uj - m).exp();
        }
    }
    let s0: f64 = e[0].iter().sum();
    let s1: f64 = e[1].iter().sum();
    let s2: f64 = e[2].iter().sum();
    perms
        .iter()
        .map(|&[a, b, c]| e[0][a] / s0 * e[1][b] / (s1 - e[1][a]) * e[2][c] / (s2 - e[2][a] - e[2][b]))
        .collect()
}

/// Four boats, main line and confidence from trifecta probabilities. Boats in `scratched` are treated as
/// non-starters: their combos are dropped and the rest renormalised (bets on them are refunded).
/// 確率の補正: p に 120 個の比を掛けて、合計を 1 に戻す。比が 120 個でなければ、そのまま。
fn calibrated(p: &[f64], ratio: &[f64]) -> Vec<f64> {
    if ratio.len() != p.len() {
        return p.to_vec();
    }
    let mut q: Vec<f64> = p.iter().zip(ratio).map(|(a, r)| a * r).collect();
    let s: f64 = q.iter().sum();
    if s > 0.0 {
        q.iter_mut().for_each(|x| *x /= s);
    }
    q
}

/// 4艇と本線の 6 点(と黄色の★の判定)は、重みから出たままの確率で選ぶ。画面に出す確率(各点、本線、ボックス、3着以内)と★は、
/// 補正した確率(`pr.ratio`)で出す。
pub fn select(pr: &Params, perms: &[[usize; 3]], mut p: Vec<f64>, scratched: &[usize]) -> Prediction {
    if !scratched.is_empty() {
        for (i, c) in perms.iter().enumerate() {
            if c.iter().any(|j| scratched.contains(j)) {
                p[i] = 0.0;
            }
        }
        let s: f64 = p.iter().sum();
        if s > 0.0 {
            p.iter_mut().for_each(|x| *x /= s);
        }
    }
    let mut top3 = [0.0; 6];
    for (i, c) in perms.iter().enumerate() {
        for &j in c {
            top3[j] += p[i];
        }
    }
    let mut boats: Vec<usize> = (0..6).filter(|j| !scratched.contains(j)).collect();
    boats.sort_by(|&a, &b| top3[b].partial_cmp(&top3[a]).unwrap().then(a.cmp(&b)));
    let four: Vec<usize> = boats[..4.min(boats.len())].to_vec();
    // 本線は、120 通り全体の確率の高い 6 点(2026-12-17 から。それまでは 4 艇の中の 6 点)。4 艇とボックス(24 点)はそのまま
    let mut ranked: Vec<usize> = (0..120).collect();
    ranked.sort_by(|&a, &b| p[b].partial_cmp(&p[a]).unwrap().then(a.cmp(&b)));
    let line: Vec<usize> = ranked[..6].to_vec();
    let (agree, dist) = agreement(perms, &p, &top3);
    let b1 = scratched.is_empty() && agree && dist >= B1_MIN_DIST;
    // 画面に出す確率は、補正したもの
    let pc = calibrated(&p, &pr.ratio);
    let mut top3c = [0.0; 6];
    for (i, c) in perms.iter().enumerate() {
        for &j in c {
            top3c[j] += pc[i];
        }
    }
    let p_box: f64 = perms.iter().enumerate().filter(|(_, c)| c.iter().all(|j| four.contains(j))).map(|(i, _)| pc[i]).sum();
    let p_line: f64 = line.iter().map(|&i| pc[i]).sum();
    let star = 1 + pr.cuts.iter().filter(|&&c| c <= p_line).count() as u8;
    let mut raw_w1 = [0.0; 6];
    for (i, c) in perms.iter().enumerate() {
        raw_w1[c[0]] += p[i];
    }
    Prediction { p: pc, top3: top3c, four, line, p_line, p_box, star, b1, raw_top3: top3, raw_w1 }
}

/// Return (in 100-yen units) of buying every combo in `bets` for 100 yen each, given the race result.
pub fn settle(perms: &[[usize; 3]], bets: &[usize], r: &crate::data::RaceResult) -> f64 {
    if r.void {
        return bets.len() as f64;
    }
    bets.iter()
        .map(|&i| {
            let c = perms[i];
            if c.iter().any(|j| r.refund.contains(j)) {
                1.0
            } else if Some(c) == r.combo {
                r.yen as f64 / 100.0
            } else {
                0.0
            }
        })
        .sum()
}

/// Combos inside the four boats.
pub fn box_combos(perms: &[[usize; 3]], four: &[usize]) -> Vec<usize> {
    (0..perms.len()).filter(|&i| perms[i].iter().all(|j| four.contains(j))).collect()
}

#[cfg(test)]
mod b1_tests {
    use super::*;

    /// 別の実装(Python)で計算した値と同じになることを確かめる。入力は 3 つの重みから作った確率。
    fn case(e: [[f64; 6]; 3]) -> (bool, u32) {
        let perms = perms();
        let s: Vec<f64> = e.iter().map(|x| x.iter().sum()).collect();
        let p: Vec<f64> = perms
            .iter()
            .map(|&[a, b, c]| e[0][a] / s[0] * e[1][b] / (s[1] - e[1][a]) * e[2][c] / (s[2] - e[2][a] - e[2][b]))
            .collect();
        let mut top3 = [0.0; 6];
        for (i, c) in perms.iter().enumerate() {
            for &j in c {
                top3[j] += p[i];
            }
        }
        agreement(&perms, &p, &top3)
    }

    #[test]
    fn agreement_matches_the_reference() {
        let same = [2.0, 1.5, 1.0, 0.5, 0.2, 0.1];
        assert_eq!(case([same, same, same]), (true, 0));
        assert_eq!(case([[1.0; 6]; 3]), (true, 0));
        assert_eq!(
            case([[3.0, 0.5, 0.4, 0.3, 1.0, 0.2], [1.0, 0.9, 0.8, 0.7, 0.6, 0.5], [0.5, 0.6, 1.8, 1.7, 0.4, 0.3]]),
            (false, 8)
        );
        assert_eq!(
            case([[0.2, 0.3, 2.5, 0.4, 0.5, 0.6], [0.9, 1.1, 1.0, 2.4, 0.5, 0.4], [0.3, 0.9, 1.2, 1.0, 1.1, 2.0]]),
            (false, 6)
        );
        assert_eq!(
            case([[2.1, 0.3, 1.7, 0.9, 2.7, 0.3], [2.1, 2.6, 0.8, 2.7, 2.6, 0.2], [2.2, 0.1, 1.6, 1.4, 0.7, 1.0]]),
            (true, 4)
        );
        assert_eq!(
            case([[1.2, 2.4, 1.0, 1.9, 1.6, 0.4], [2.3, 2.5, 1.5, 1.2, 2.8, 1.2], [2.7, 1.3, 1.2, 1.1, 0.3, 0.9]]),
            (true, 6)
        );
        assert_eq!(
            case([[2.6, 0.2, 0.5, 2.8, 2.5, 0.8], [1.1, 0.2, 0.5, 0.1, 1.8, 1.9], [0.5, 2.5, 1.5, 1.8, 2.0, 0.7]]),
            (true, 10)
        );
    }
}

#[cfg(test)]
mod guide_tests {
    use super::*;

    #[test]
    fn guide_needs_a_race_and_compares_only_with_enough() {
        assert!(guide(&[], None).is_none());
        let g = guide(&[0.3; GUIDE_MIN_RACES], None).unwrap();
        assert!((g.mean - 0.3).abs() < 1e-12);
        assert_eq!(g.level, None);
        // 少ない本数は、線があっても平均だけ
        let b = Band { lo: 0.32, hi: 0.35 };
        assert_eq!(guide(&[0.4; GUIDE_MIN_RACES - 1], Some(b)).unwrap().level, None);
        assert_eq!(guide(&[0.4; GUIDE_MIN_RACES], Some(b)).unwrap().level, Some(Level::High));
    }

    #[test]
    fn guide_levels_against_a_band() {
        let b = Band { lo: 0.32, hi: 0.35 };
        let lvl = |m: f64| guide(&vec![m; 10], Some(b)).unwrap().level;
        assert_eq!(lvl(0.36), Some(Level::High));
        assert_eq!(lvl(0.35), Some(Level::High));
        assert_eq!(lvl(0.335), Some(Level::Normal));
        assert_eq!(lvl(0.32), Some(Level::Low));
        assert_eq!(lvl(0.30), Some(Level::Low));
    }

    #[test]
    fn band_from_own_record_needs_28_days() {
        let v: Vec<f64> = (0..GUIDE_MIN_DAYS - 1).map(|i| 0.3 + i as f64 * 0.001).collect();
        assert!(band_from_means(&v).is_none());
        let v: Vec<f64> = (0..100).map(|i| 0.3 + i as f64 * 0.001).collect();
        let b = band_from_means(&v).unwrap();
        assert!((b.lo - 0.32).abs() < 0.002 && (b.hi - 0.38).abs() < 0.002, "{b:?}");
    }

    #[test]
    fn table_lines_are_used_only_for_the_apps_own_weights() {
        let r: RemoteRef = serde_json::from_str(r#"{"version":"w1","version_b1":"b1","all":{"lo":0.33,"hi":0.35},"yellow":{"lo":0.25,"hi":0.32},"note":"x"}"#).unwrap();
        let own = r.for_weights("w1", "b1").unwrap();
        assert_eq!(own.all, Band { lo: 0.33, hi: 0.35 });
        assert!(r.for_weights("w2", "b1").is_none(), "other main weights");
        assert!(r.for_weights("w1", "b2").is_none(), "other yellow-star weights");
        // 表の線が使えないときは、同梱の線
        assert_eq!(effective_ref(None), day_ref().copied());
        assert_eq!(effective_ref(Some(own)), Some(own));
    }

    #[test]
    fn shipped_reference_is_readable_and_ordered() {
        let r = day_ref().expect("day_ref.json");
        assert!(r.all.lo < r.all.hi && r.yellow.lo < r.yellow.hi);
        assert!(r.yellow.hi < r.all.lo, "yellow races have a lower hit probability");
    }
}

#[cfg(test)]
mod calibration_tests {
    use super::*;

    fn some_p(perms: &[[usize; 3]]) -> Vec<f64> {
        // 1・2・3 号艇が強い、確率の分布(合計 1)
        let w = [6.0, 3.0, 2.0, 1.5, 1.0, 0.5];
        let mut p: Vec<f64> = perms.iter().map(|c| w[c[0]] * w[c[1]] * w[c[2]]).collect();
        let s: f64 = p.iter().sum();
        p.iter_mut().for_each(|x| *x /= s);
        p
    }

    #[test]
    fn calibration_changes_the_shown_probabilities_but_not_the_choice() {
        let perms = perms();
        let mut pr = params();
        pr.ratio = vec![];
        let raw = select(&pr, &perms, some_p(&perms), &[]);
        // 5・6 号艇が入る組み合わせの確率を 2 倍にする補正
        pr.ratio = perms.iter().map(|c| if c.contains(&4) || c.contains(&5) { 2.0 } else { 1.0 }).collect();
        let cal = select(&pr, &perms, some_p(&perms), &[]);
        assert_eq!(raw.four, cal.four, "4艇は、もとの確率で選ぶ");
        assert_eq!(raw.line, cal.line, "本線の 6 点も、もとの確率で選ぶ");
        assert_eq!(raw.b1, cal.b1, "黄色の★の判定も、もとの確率");
        assert!((cal.p.iter().sum::<f64>() - 1.0).abs() < 1e-9, "補正したあとも、合計は 1");
        assert!((cal.top3.iter().sum::<f64>() - 3.0).abs() < 1e-9);
        // 本線の 6 点は 5・6 号艇を含まないので、補正で合計が 1 に戻るぶん、確率は下がる
        assert!(cal.p_line < raw.p_line);
        assert!(cal.top3[4] > raw.top3[4] && cal.top3[5] > raw.top3[5]);
    }

    #[test]
    fn a_ratio_of_the_wrong_length_is_ignored() {
        let perms = perms();
        let mut pr = params();
        let base = select(&pr, &perms, some_p(&perms), &[]);
        pr.ratio = vec![2.0; 7];
        let odd = select(&pr, &perms, some_p(&perms), &[]);
        pr.ratio = vec![];
        let none = select(&pr, &perms, some_p(&perms), &[]);
        assert_eq!(odd.p_line, none.p_line);
        assert!(base.p_line != none.p_line || params().ratio.is_empty(), "同梱の重みには補正の比が入っている");
    }

    #[test]
    fn calibration_keeps_scratched_boats_at_zero() {
        let perms = perms();
        let mut pr = params();
        pr.ratio = perms.iter().map(|c| if c.contains(&3) { 3.0 } else { 1.0 }).collect();
        let cal = select(&pr, &perms, some_p(&perms), &[5]);
        for (i, c) in perms.iter().enumerate() {
            if c.contains(&5) {
                assert_eq!(cal.p[i], 0.0);
            }
        }
        assert!((cal.p.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn shipped_weights_carry_a_ratio_for_every_trifecta() {
        let pr = params();
        assert_eq!(pr.ratio.len(), 120);
        assert!(pr.ratio.iter().all(|&r| r > 0.0 && r < 10.0));
    }

    #[test]
    fn direct_features_are_built_as_in_the_training() {
        let et = [Some(6.70), Some(6.80), Some(6.80), Some(6.80), Some(6.80), Some(6.90)];
        let ex = direct_extra(&et, Some(4.0), Some(5.0), &[2, 1, 3, 4, 5, 6]);
        // 展示タイム: 平均 6.80 より 0.1 秒速い 1号艇は d = +1.0、遅い 6号艇は d = -1.0。1号艇だけの d の列は、1号艇にだけ入る
        assert!((ex[0][0] - 1.0).abs() < 1e-9 && (ex[0][1] - 1.0).abs() < 1e-9);
        assert!((ex[5][0] + 1.0).abs() < 1e-9 && ex[5][1] == 0.0);
        // 風÷5 と 波÷10 は、艇番ごとの列に入る
        assert!((ex[0][2] - 0.8).abs() < 1e-9 && ex[0][3] == 0.0 && (ex[0][8] - 0.5).abs() < 1e-9);
        assert!((ex[5][7] - 0.8).abs() < 1e-9 && (ex[5][13] - 0.5).abs() < 1e-9);
        // 進入: 1号艇が 2コース、2号艇が 1コースなら、動きは +1 と -1
        assert_eq!((ex[0][14], ex[0][15]), (1.0, 1.0));
        assert_eq!((ex[1][14], ex[1][15]), (-1.0, 1.0));
        assert_eq!((ex[2][14], ex[2][15]), (0.0, 0.0));
        // 展示タイムが 1 艇でも欠けたら、d は 0(風・波・進入だけ)
        let mut miss = et;
        miss[3] = None;
        let ex = direct_extra(&miss, Some(4.0), None, &[1, 2, 3, 4, 5, 6]);
        assert!(ex.iter().all(|r| r[0] == 0.0 && r[1] == 0.0));
        assert!((ex[0][2] - 0.8).abs() < 1e-9 && ex[0][8] == 0.0);
    }
}

#[cfg(test)]
mod restar_tests {
    use super::*;

    fn pred(p_line: f64, star: u8) -> Prediction {
        Prediction { p: vec![], top3: [0.0; 6], four: vec![], line: vec![], p_line, p_box: 0.0, star, b1: false, raw_top3: [0.0; 6], raw_w1: [0.0; 6] }
    }

    #[test]
    fn star_drops_only_for_the_hard_conditions_and_only_near_a_cut() {
        let mut pr = params().clone();
        pr.pick_vote.clear();
        pr.star_shift = [("final".to_string(), -0.15), ("v3".to_string(), -0.13), ("wave5".to_string(), -0.2)].into_iter().collect();
        let c = pr.cuts[1];
        // 境界のすぐ上: 優勝戦なら 1 つ下がる。準優勝戦と、条件のない場では下がらない
        let mut a = pred(c + 0.005, 3);
        pr.restar(&mut a, "優勝戦", 5, 7, None, false);
        assert_eq!(a.star, 2);
        let mut b = pred(c + 0.005, 3);
        pr.restar(&mut b, "準優勝戦", 5, 7, None, false);
        assert_eq!(b.star, 3);
        // 波は直前情報があるときだけ
        let mut d = pred(c + 0.005, 3);
        pr.restar(&mut d, "予選", 5, 7, None, false);
        assert_eq!(d.star, 3);
        pr.restar(&mut d, "予選", 5, 7, Some(6.0), false);
        assert_eq!(d.star, 2);
        // 境界から離れていれば変わらない
        let mut e = pred(c + 0.05, 3);
        pr.restar(&mut e, "優勝戦", 5, 7, Some(12.0), false);
        assert_eq!(e.star, 3);
    }

    #[test]
    fn pick_votes_move_the_star_and_races_without_a_pick_lose_one() {
        let mut pr = params().clone();
        pr.star_shift.clear();
        pr.pick_vote = [
            ("ven".to_string(), [("24".to_string(), 1), ("4".to_string(), -1)].into_iter().collect()),
            ("rno".to_string(), [("7".to_string(), 1), ("4".to_string(), -1)].into_iter().collect()),
            ("typ".to_string(), [("予選".to_string(), 1), ("一般".to_string(), -1), ("特選".to_string(), -1)].into_iter().collect()),
        ]
        .into_iter()
        .collect();
        let with_pick = |star: u8| {
            let mut a = pred(0.3, star);
            a.p = vec![0.01; 120];
            a.p[0] = 0.2;
            a
        };
        // 票の合計が正なら 1 つ上がる。★5 はそのまま
        let mut a = with_pick(3);
        pr.restar(&mut a, "予選", 24, 7, None, false);
        assert_eq!(a.star, 4);
        let mut a = with_pick(5);
        pr.restar(&mut a, "予選", 24, 7, None, false);
        assert_eq!(a.star, 5);
        // 負なら 1 つ下がる。★1 はそのまま
        let mut a = with_pick(3);
        pr.restar(&mut a, "予選", 4, 4, None, false);
        assert_eq!(a.star, 2);
        let mut a = with_pick(1);
        pr.restar(&mut a, "予選", 4, 4, None, false);
        assert_eq!(a.star, 1);
        // 合計が 0 なら変わらない(場が +1、種類が −1)
        let mut a = with_pick(3);
        pr.restar(&mut a, "特選", 24, 1, None, false);
        assert_eq!(a.star, 3);
        // 厳選のないレースは、条件にかかわらず★が 1 つ下がる。★1 はそのまま
        let mut a = pred(0.3, 3);
        a.p = vec![0.01; 120];
        pr.restar(&mut a, "予選", 24, 7, None, false);
        assert_eq!(a.star, 2);
        let mut a = pred(0.3, 1);
        a.p = vec![0.01; 120];
        pr.restar(&mut a, "予選", 24, 7, None, false);
        assert_eq!(a.star, 1);
        // 票の表が空なら(検証に通らなかったとき)、厳選の有無でも変えない
        pr.pick_vote.clear();
        let mut a = pred(0.3, 3);
        a.p = vec![0.01; 120];
        pr.restar(&mut a, "予選", 24, 7, None, false);
        assert_eq!(a.star, 3);
        assert_eq!(race_type("準優勝戦"), "準優");
        assert_eq!(race_type("優勝戦"), "優勝");
    }

    #[test]
    fn a_hard_condition_wins_over_an_up_vote() {
        let mut pr = params().clone();
        pr.star_shift = [("v3".to_string(), -0.0001)].into_iter().collect();
        pr.pick_vote = [("ven".to_string(), [("3".to_string(), 1), ("24".to_string(), 1)].into_iter().collect())].into_iter().collect();
        let with_pick = |star: u8| {
            let mut a = pred(0.3, star);
            a.p = vec![0.01; 120];
            a.p[0] = 0.2;
            a
        };
        // 江戸川(当たりにくい条件)は、票が +1 でも、★は上がらない(確率から付け直した★のまま。p_line 0.3 は★2)
        let mut a = with_pick(3);
        pr.restar(&mut a, "予選", 3, 7, None, false);
        assert_eq!(a.star, 2);
        // 条件のない場は、票で上がる
        let mut a = with_pick(3);
        pr.restar(&mut a, "予選", 24, 7, None, false);
        assert_eq!(a.star, 4);
        // 票が負なら、当たりにくい条件のレースでも下がる
        pr.pick_vote = [("ven".to_string(), [("3".to_string(), -1)].into_iter().collect())].into_iter().collect();
        let mut a = with_pick(3);
        pr.restar(&mut a, "予選", 3, 7, None, false);
        assert_eq!(a.star, 1);
    }

    /// 研究側(pickvote.py)が書き出した検証年のレースで、★の付け方(確率のずれ、厳選の有無、票)が、Python と一致するか。
    /// 手で動かす: KM_STAR_PARITY=<pickvote.py の出力のフォルダ> cargo test --release star_parity -- --ignored
    #[test]
    #[ignore]
    fn star_parity_with_the_research_script() {
        let Ok(dir) = std::env::var("KM_STAR_PARITY") else { return };
        for (file, direct) in [("parity-params.jsonl", false), ("parity-params-direct.jsonl", true)] {
            let pr = if direct { params_direct().clone() } else { params() };
            let text = std::fs::read_to_string(format!("{dir}/{file}")).expect(file);
            let (mut n, mut bad) = (0, 0);
            for l in text.lines() {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                let p: Vec<f64> = v["p"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
                let pl = v["pl"].as_f64().unwrap();
                let base = 1 + pr.cuts.iter().filter(|&&c| c <= pl).count() as u8;
                let mut a = pred(pl, base);
                a.p = p;
                let wave = v["wave"].as_f64();
                pr.restar(&mut a, v["name"].as_str().unwrap(), v["ven"].as_u64().unwrap() as u32, v["rno"].as_u64().unwrap() as u32, wave, v["miss"].as_bool().unwrap_or(false));
                n += 1;
                if a.star as u64 != v["star"].as_u64().unwrap() {
                    bad += 1;
                    if bad <= 5 {
                        eprintln!("{file}: 不一致 {} ven {} rno {} rust {} python {}", v["name"], v["ven"], v["rno"], a.star, v["star"]);
                    }
                }
            }
            eprintln!("{file}: {n} レース、不一致 {bad}");
            assert_eq!(bad, 0, "{file}");
        }
    }

    #[test]
    fn the_losing_conditions_take_one_more_star() {
        let mut pr = params().clone();
        pr.star_shift.clear();
        pr.pick_vote = [("ven".to_string(), [("24".to_string(), 0)].into_iter().collect())].into_iter().collect();
        let with_pick = |star: u8| {
            let mut a = pred(0.3, star);
            a.p = vec![0.01; 120];
            a.p[0] = 0.2;
            a
        };
        // 10R、準優勝戦、一般戦は、★が 1 つ下がる(★1 はそのまま)
        for (name, rno) in [("予選", 10), ("準優勝戦", 7), ("一般戦", 7)] {
            let mut a = with_pick(4);
            pr.restar(&mut a, name, 24, rno, None, false);
            assert_eq!(a.star, 3, "{name} {rno}R");
        }
        let mut a = with_pick(1);
        pr.restar(&mut a, "一般戦", 24, 10, None, false);
        assert_eq!(a.star, 1);
        // 欠場のあるレースも下がる。ほかの条件がなければ、そのまま
        let mut a = with_pick(4);
        pr.restar(&mut a, "予選", 24, 7, None, true);
        assert_eq!(a.star, 3);
        let mut a = with_pick(4);
        pr.restar(&mut a, "予選", 24, 7, None, false);
        assert_eq!(a.star, 4);
        // 票の表が空(検証に通らなかったとき)なら、下げない
        pr.pick_vote.clear();
        let mut a = with_pick(4);
        pr.restar(&mut a, "予選", 24, 10, None, true);
        assert_eq!(a.star, 4);
    }
}
