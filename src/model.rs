//! 前日の3連単のモデル。1着、2着、3着を段ごとの条件つき logit で出す。
use crate::data::{Race, Racer, Table};
use serde::Deserialize;
use std::collections::HashMap;

pub const NF: usize = 85;
/// 展示のあとに分かる特徴の数(展示タイム、風と波、進入の 16 と、チルト・整備・風向の 17)。直前版の重みは、NF + NX 個を使う。
pub const NX: usize = 33;

/// 直前情報のうち、チルト・整備・風向。艇の並びは艇番順。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DirectMore {
    pub tilt: [Option<f64>; 6],
    /// 交換した部品の数(部品の種類の数)。
    pub nparts: [u8; 6],
    /// ピストン・シリンダ・クランクシャフト(公式の表記はシャフト)のどれかを交換したか。
    pub major: [bool; 6],
    /// プロペラが新品か。
    pub newprop: [bool; 6],
    /// 風向の番号(公式のページの is-wind の番号。スタートラインに対する向きで、5 が追い風、13 が向かい風、17 が無風)。
    pub wdir: Option<u32>,
}

impl DirectMore {
    /// 公式の部品の表記(「リング×２」など)から、数と、大きな部品を替えたかを数える。
    pub fn set_parts(&mut self, j: usize, parts: &[String]) {
        self.nparts[j] = parts.len().min(255) as u8;
        self.major[j] = parts.iter().any(|p| matches!(p.split('×').next().unwrap_or("").trim(), "ピストン" | "シリンダ" | "シャフト"));
    }
}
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
    /// レースの種類の読み方。"fixed": 準優勝戦を準優と読む。空: 優勝と読む。
    /// 重みは学習したときの読み方で計算する。
    #[serde(default)]
    pub rclass: String,
    /// ★だけに効く、当たりにくい条件の補正(本線の確率を logit でずらす量)。キー: final(優勝戦)、v2(戸田)、v3(江戸川)、wave5(波 5〜9cm)、wave10(波 10cm 以上)。
    #[serde(default)]
    pub star_shift: HashMap<String, f64>,
    /// ★の付け方(厳選の回収率の予測)。厳選のあるレースは、予測した回収率の高い順に★1〜★5。厳選のないレースは★1。ない(空)とき: 確率から付けた★のまま。
    #[serde(default)]
    pub pick_score: Option<PickScore>,
    /// 黄色の★の区切り(★の得点の上位 5%・4%・3%・2%・1% の下限。小さい順)。得点が区切り以上の数だけ、黄色の★をつける(0〜5)。
    /// 前日と直前は、それぞれの得点で同じ割合を使う。
    #[serde(default)]
    pub yellow_cuts: Vec<f64>,
}

/// 厳選の回収率を予測する式(リッジ回帰)。項目の並びは `pick_features`。z = (項目 − mu) / sd、得点 = w・z。
/// ★は 1 + (cuts のうち得点以下の数)。
#[allow(dead_code)]
#[derive(Deserialize, Clone)]
pub struct PickScore {
    pub w: Vec<f64>,
    pub mu: Vec<f64>,
    pub sd: Vec<f64>,
    pub cuts: Vec<f64>,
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

/// 厳選の回収率を予測する項目(厳選のあるレースだけ。ないときは None)。p.star は、確率から付けた★(star_shift 込み)。
/// 並び: 定数、厳選の確率の合計、1 点目の確率、点数、頭が 1 号艇の割合、頭が 4〜6 号艇の割合、確率の上位 4 点の合計、元の★、場(24)、レース番号(12)、種類(優勝・準優・特選・予選・一般)。
pub fn pick_features(p: &Prediction, race_name: &str, venue: u32, rno: u32) -> Option<Vec<f64>> {
    static PERMS: std::sync::OnceLock<Vec<[usize; 3]>> = std::sync::OnceLock::new();
    let perms = PERMS.get_or_init(perms);
    let sel = picks(p);
    if sel.is_empty() {
        return None;
    }
    let n = sel.len() as f64;
    let ps: Vec<f64> = sel.iter().map(|&i| p.p[i]).collect();
    let head = |f: &dyn Fn(usize) -> bool| sel.iter().filter(|&&i| f(perms[i][0])).count() as f64 / n;
    let mut order: Vec<usize> = (0..p.p.len()).collect();
    order.sort_by(|&a, &b| p.p[b].partial_cmp(&p.p[a]).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    let top4: f64 = order.iter().take(4).map(|&i| p.p[i]).sum();
    let mut f = vec![1.0, ps.iter().sum(), ps[0], n, head(&|h| h == 0), head(&|h| h >= 3), top4, p.star as f64];
    f.extend((1..=24).map(|v| (venue == v) as u8 as f64));
    f.extend((1..=12).map(|r| (rno == r) as u8 as f64));
    f.extend(["優勝", "準優", "特選", "予選", "一般"].iter().map(|t| (race_type(race_name) == *t) as u8 as f64));
    Some(f)
}

impl Params {
    /// 当たりにくい条件(優勝戦、江戸川、戸田、波の高さ)に当てはまるぶん、本線の確率をずらして★をつけ直す。
    /// 確率や買い目、的中の目安(日の水準)は変えない。波は直前情報があるときだけ(wave が None なら見ない)。
    pub fn restar(&self, p: &mut Prediction, race_name: &str, venue: u32, rno: u32, wave: Option<f64>) {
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
        // 厳選の回収率の予測で★を付け直す(厳選のないレースは★1)
        if let Some(ps) = &self.pick_score {
            let z = pick_features(p, race_name, venue, rno).map(|x| x.iter().zip(&ps.w).zip(ps.mu.iter().zip(&ps.sd)).map(|((v, w), (m, d))| (v - m) / d * w).sum::<f64>());
            p.star = z.map_or(1, |z| 1 + ps.cuts.iter().filter(|&&c| c <= z).count() as u8);
            // 黄色の★: 厳選のあるレースだけ。得点の上位 5% で 1 つ、4% で 2 つ、3% で 3 つ、2% で 4 つ、1% で 5 つ
            p.yellow = z.map_or(0, |z| self.yellow_cuts.iter().filter(|&&c| c <= z).count() as u8);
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
}

/// 毎日の表で配られる線。線は、その重みの確率に対するものなので、重みの版(`version`)を添える。
/// 表にある黄色の★の線などの、ほかの項目は読まない。
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct RemoteRef {
    pub version: String,
    pub all: Band,
}

impl RemoteRef {
    /// このアプリの重みの版と同じときだけ、線を使う(重みが変わったあとに、古い線が残っても使わない)。
    pub fn for_weights(&self, weights: &str) -> Option<DayRef> {
        (self.version == weights).then_some(DayRef { all: self.all })
    }
}

/// 使う線: 表で配られた線(重みの版が同じもの)があればそれ、なければ同梱の線。
pub fn effective_ref(from_table: Option<DayRef>) -> Option<DayRef> {
    from_table.or_else(|| day_ref().copied())
}

/// 全レースの線(同梱。読めなければ None で、比べずに平均だけを出す)。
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
/// 進入の動き(コース-枠、変わったか)。展示タイムが 6 艇ぶんそろわない(5 秒未満か 8.5 秒以上を含む)ときは d=0。
/// 続けて、チルト(値、1.0 以上か)、整備(部品の数 / 3、上限 3。大きな部品を替えたか。新品のプロペラか)、風向(風速 × 追い風の成分 / 5、
/// 風速 × 横風の成分 / 5 を艇番ごとの列に。向き = (番号 − 5) × 22.5 度。無風・不明は 0)。
pub fn direct_extra(et: &[Option<f64>; 6], wind: Option<f64>, wave: Option<f64>, course: &[usize; 6], more: &DirectMore) -> [[f64; NX]; 6] {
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
    let (tail, cross) = match more.wdir {
        Some(w) if (1..=16).contains(&w) => {
            let a = ((w as f64 - 5.0) * 22.5).to_radians();
            (wind * a.cos(), wind * a.sin())
        }
        _ => (0.0, 0.0),
    };
    for j in 0..6 {
        let t = more.tilt[j].unwrap_or(0.0);
        out[j][16] = t;
        out[j][17] = if t >= 1.0 { 1.0 } else { 0.0 };
        out[j][18] = more.nparts[j].min(3) as f64 / 3.0;
        out[j][19] = if more.major[j] { 1.0 } else { 0.0 };
        out[j][20] = if more.newprop[j] { 1.0 } else { 0.0 };
        out[j][21 + j] = tail / 5.0;
        out[j][27 + j] = cross / 5.0;
    }
    out
}

/// 直前版の予想: 前日までの特徴 `x` に、展示のあとの特徴 `ex` を足して、直前版の重みで出す。黄色の★の判定は、前日の予想のものを使う(呼ぶ側で写す)。
pub fn predict_direct(perms: &[[usize; 3]], x: &[[f64; NF]; 6], ex: &[[f64; NX]; 6]) -> Prediction {
    let pr = params_direct();
    let p = trifecta_with(pr, perms, NF + NX, &|j, k| if k < NF { x[j][k] } else { ex[j][k - NF] });
    select(pr, perms, p, &[])
}

/// 順序つきの3連単 120 通り。itertools.permutations の順。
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

/// `fixed`: 準優勝戦は「優勝」も含むので、先に「準優」を探す。
/// `fixed` でないときは、準優勝戦を優勝と読む。
fn rclass(name: &str, fixed: bool) -> i32 {
    let first: [(&str, i32); 2] = if fixed { [("準優", 1), ("優勝", 0)] } else { [("優勝", 0), ("準優", 1)] };
    for (k, v) in first.into_iter().chain([("ドリーム", 2), ("選抜", 2), ("特選", 2), ("特賞", 2), ("予選", 3)]) {
        if name.contains(k) {
            return v;
        }
    }
    4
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
        assert!(!params().rclass_fixed());
    }
}

fn truthy(x: Option<f64>) -> Option<f64> {
    x.filter(|v| *v != 0.0)
}

/// 6 艇の項目の行(重みを学習したときと同じ並び)。
/// `table`: `ymd` より前の日のグレードと回数(None なら、ふつうの開催で履歴なし)。
/// `fixed`: 重みのレースの種類の読み方(Params::rclass_fixed)。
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
    pub p: Vec<f64>,      // 3連単 120 通り
    pub top3: [f64; 6],   // P(その艇が3着以内に入る)
    pub four: Vec<usize>, // 艇の添字 0..6
    pub line: Vec<usize>, // 買い目の添字、確率の高い順
    pub p_line: f64,
    pub p_box: f64,
    pub star: u8,
    /// 黄色の★の数(0〜5)。厳選の回収率の予測の得点が、全レースの上位 5% で 1、4% で 2、3% で 3、2% で 4、1% で 5。
    pub yellow: u8,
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

pub fn predict(pr: &Params, perms: &[[usize; 3]], x: &[[f64; NF]; 6]) -> Prediction {
    select(pr, perms, trifecta(pr, perms, x), &[])
}

/// 3連単 120 通りの確率。重みは先頭の `pr.mu.len()` 個の項目を使う。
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

/// 3連単の確率から、4 艇、本線、自信度を出す。`scratched` の艇は
/// 出走しないものとして扱い、その買い目を除いて残りを正規化し直す(その艇の舟券は返還)。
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

/// 4艇と本線の 6 点は、重みから出たままの確率で選ぶ。画面に出す確率(各点、本線、ボックス、3着以内)と★は、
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
    // 本線は、120 通り全体の確率の高い 6 点。4 艇の外の艇が入ることもある
    let mut ranked: Vec<usize> = (0..120).collect();
    ranked.sort_by(|&a, &b| p[b].partial_cmp(&p[a]).unwrap().then(a.cmp(&b)));
    let line: Vec<usize> = ranked[..6].to_vec();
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
    Prediction { p: pc, top3: top3c, four, line, p_line, p_box, star, yellow: 0, raw_top3: top3, raw_w1 }
}

/// レース結果に対して、`bets` の買い目をそれぞれ 100 円ずつ買ったときの払戻(100 円単位)。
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

/// 4 艇の中の買い目。
pub fn box_combos(perms: &[[usize; 3]], four: &[usize]) -> Vec<usize> {
    (0..perms.len()).filter(|&i| perms[i].iter().all(|j| four.contains(j))).collect()
}

#[cfg(test)]
mod yellow_tests {
    use super::*;

    /// 得点が区切り以上の数だけ、黄色の★(0〜5)。前日と直前は、それぞれの区切りで同じ割合。
    fn tier(cuts: &[f64], z: f64) -> u8 {
        cuts.iter().filter(|&&c| c <= z).count() as u8
    }

    #[test]
    fn yellow_cuts_are_five_ascending_and_the_two_weights_use_the_same_shares() {
        let own = params();
        for pr in [&own, params_direct()] {
            assert_eq!(pr.yellow_cuts.len(), 5);
            assert!(pr.yellow_cuts.windows(2).all(|w| w[0] < w[1]));
            // 黄色の★1 の下限は、★5 の下限(★の 5 区分の上端)に近い(上位 5% と ★5 の約 4.8%)
            let star5 = *pr.pick_score.as_ref().unwrap().cuts.last().unwrap();
            assert!((pr.yellow_cuts[0] - star5).abs() < 0.02, "{} {}", pr.yellow_cuts[0], star5);
        }
        assert_eq!(params().yellow_cuts.len(), params_direct().yellow_cuts.len());
    }

    #[test]
    fn count_of_yellow_stars_follows_the_score() {
        let c = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(tier(&c, 0.99), 0);
        assert_eq!(tier(&c, 1.0), 1);
        assert_eq!(tier(&c, 3.5), 3);
        assert_eq!(tier(&c, 5.0), 5);
        assert_eq!(tier(&c, 9.0), 5);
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
        // 表に、黄色の★の線や旧い版の項目があっても、読める(使わない)
        let r: RemoteRef = serde_json::from_str(r#"{"version":"w1","version_b1":"2026-12-14","all":{"lo":0.33,"hi":0.35},"yellow":{"lo":0.25,"hi":0.32},"note":"x"}"#).unwrap();
        let own = r.for_weights("w1").unwrap();
        assert_eq!(own.all, Band { lo: 0.33, hi: 0.35 });
        assert!(r.for_weights("w2").is_none(), "other main weights");
        // 表の線が使えないときは、同梱の線
        assert_eq!(effective_ref(None), day_ref().copied());
        assert_eq!(effective_ref(Some(own)), Some(own));
    }

    #[test]
    fn shipped_reference_is_readable_and_ordered() {
        let r = day_ref().expect("day_ref.json");
        assert!(r.all.lo < r.all.hi);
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
        let ex = direct_extra(&et, Some(4.0), Some(5.0), &[2, 1, 3, 4, 5, 6], &DirectMore::default());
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
        let ex = direct_extra(&miss, Some(4.0), None, &[1, 2, 3, 4, 5, 6], &DirectMore::default());
        assert!(ex.iter().all(|r| r[0] == 0.0 && r[1] == 0.0));
        assert!((ex[0][2] - 0.8).abs() < 1e-9 && ex[0][8] == 0.0);
    }

    /// 直前の確率が、基準の計算結果と一致するか。直前情報の生の値(風、風向、波、進入、チルト、部品、プロペラ)から、
    /// アプリの式で項目を作って比べる。手で動かす: KM_DIRECT_PARITY=<JSON> cargo test --release direct_parity -- --ignored --nocapture
    #[test]
    #[ignore]
    fn direct_parity_with_reference_values() {
        let Ok(path) = std::env::var("KM_DIRECT_PARITY") else { return };
        let rows: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let perms = perms();
        let pr = params_direct();
        let mut worst: f64 = 0.0;
        for r in &rows {
            let f = |v: &serde_json::Value| v.as_f64();
            let xs: Vec<Vec<f64>> = r["x"].as_array().unwrap().iter().map(|b| b.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()).collect();
            let mut x = [[0.0; NF]; 6];
            for j in 0..6 {
                x[j].copy_from_slice(&xs[j][..NF]);
            }
            let et: [Option<f64>; 6] = std::array::from_fn(|j| f(&r["et"][j]));
            let course: [usize; 6] = std::array::from_fn(|j| match r["course"][j].as_u64().unwrap_or(0) as usize { 0 => j + 1, c => c });
            let mut more = DirectMore { tilt: std::array::from_fn(|j| f(&r["tilt"][j])), wdir: r["wdir"].as_u64().map(|w| w as u32), ..Default::default() };
            for j in 0..6 {
                let parts: Vec<String> = r["parts"][j].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
                more.set_parts(j, &parts);
                more.newprop[j] = r["prop"][j].as_bool().unwrap_or(false);
            }
            let ex = direct_extra(&et, f(&r["wind"]), f(&r["wave"]), &course, &more);
            let p = trifecta_with(pr, &perms, NF + NX, &|j, k| if k < NF { x[j][k] } else { ex[j][k - NF] });
            for (i, v) in p.iter().enumerate() {
                worst = worst.max((v - r["p"][i].as_f64().unwrap()).abs());
            }
        }
        eprintln!("{} レース、確率の差の最大 {worst:e}", rows.len());
        assert!(worst < 1e-9, "{worst}");
    }

    #[test]
    fn tilt_maintenance_and_wind_direction_are_built_as_in_the_training() {
        let et = [Some(6.80); 6];
        let mut more = DirectMore { tilt: [Some(-0.5), Some(1.0), None, Some(0.5), Some(3.0), Some(0.0)], wdir: Some(5), ..Default::default() };
        more.set_parts(0, &["リング×２".into(), "ピストン".into()]);
        more.set_parts(1, &["キャブ".into(), "電気".into(), "ギヤ".into(), "キャリボ".into()]);
        more.newprop[2] = true;
        let ex = direct_extra(&et, Some(4.0), None, &[1, 2, 3, 4, 5, 6], &more);
        assert_eq!((ex[0][16], ex[0][17]), (-0.5, 0.0));
        assert_eq!((ex[1][16], ex[1][17]), (1.0, 1.0));
        assert_eq!((ex[2][16], ex[2][17]), (0.0, 0.0), "チルトが分からない艇は 0");
        assert!((ex[0][18] - 2.0 / 3.0).abs() < 1e-12 && ex[0][19] == 1.0, "部品 2 つ、ピストンは大きな部品");
        assert!(ex[1][18] == 1.0 && ex[1][19] == 0.0, "部品の数は 3 で頭打ち、どれも大きな部品ではない");
        assert_eq!((ex[2][20], ex[0][20]), (1.0, 0.0));
        // 追い風(番号 5)4m: 追い風の成分 0.8 が艇番の列に、横風は 0
        assert!((ex[0][21] - 0.8).abs() < 1e-12 && ex[0][22] == 0.0 && ex[0][27].abs() < 1e-12);
        assert!((ex[5][26] - 0.8).abs() < 1e-12);
        // 向かい風(13)は −0.8、横(9)は追い風 0・横風 0.8、無風(17)は 0
        for (w, tail, cross) in [(13, -0.8, 0.0), (9, 0.0, 0.8), (17, 0.0, 0.0)] {
            let m = DirectMore { wdir: Some(w), ..Default::default() };
            let ex = direct_extra(&et, Some(4.0), None, &[1, 2, 3, 4, 5, 6], &m);
            assert!((ex[0][21] - tail).abs() < 1e-12 && (ex[0][27] - cross).abs() < 1e-12, "{w}");
        }
    }
}

#[cfg(test)]
mod restar_tests {
    use super::*;

    fn pred(p_line: f64, star: u8) -> Prediction {
        Prediction { p: vec![], top3: [0.0; 6], four: vec![], line: vec![], p_line, p_box: 0.0, star, yellow: 0, raw_top3: [0.0; 6], raw_w1: [0.0; 6] }
    }

    #[test]
    fn star_drops_only_for_the_hard_conditions_and_only_near_a_cut() {
        let mut pr = params().clone();
        pr.pick_score = None;
        pr.star_shift = [("final".to_string(), -0.15), ("v3".to_string(), -0.13), ("wave5".to_string(), -0.2)].into_iter().collect();
        let c = pr.cuts[1];
        // 境界のすぐ上: 優勝戦なら 1 つ下がる。準優勝戦と、条件のない場では下がらない
        let mut a = pred(c + 0.005, 3);
        pr.restar(&mut a, "優勝戦", 5, 7, None);
        assert_eq!(a.star, 2);
        let mut b = pred(c + 0.005, 3);
        pr.restar(&mut b, "準優勝戦", 5, 7, None);
        assert_eq!(b.star, 3);
        // 波は直前情報があるときだけ
        let mut d = pred(c + 0.005, 3);
        pr.restar(&mut d, "予選", 5, 7, None);
        assert_eq!(d.star, 3);
        pr.restar(&mut d, "予選", 5, 7, Some(6.0));
        assert_eq!(d.star, 2);
        // 境界から離れていれば変わらない
        let mut e = pred(c + 0.05, 3);
        pr.restar(&mut e, "優勝戦", 5, 7, Some(12.0));
        assert_eq!(e.star, 3);
    }

    /// ★の付け方(確率のずれ、厳選の有無、回収率の予測)が、基準の計算結果と一致するか。
    /// 手で動かす: KM_STAR_PARITY=<基準の JSON のフォルダ> cargo test --release star_parity -- --ignored
    #[test]
    #[ignore]
    fn star_parity_with_reference_values() {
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
                pr.restar(&mut a, v["name"].as_str().unwrap(), v["ven"].as_u64().unwrap() as u32, v["rno"].as_u64().unwrap() as u32, wave);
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
    fn the_star_follows_the_predicted_pick_return_and_races_without_a_pick_are_one_star() {
        let mut pr = params().clone();
        pr.star_shift.clear();
        // 得点 = 厳選の確率の合計だけ(ほかの項目は重み 0)。区切りは 0.2・0.3・0.4・0.5
        let n = 1 + 7 + 24 + 12 + 5;
        let mut w = vec![0.0; n];
        w[1] = 1.0;
        pr.pick_score = Some(PickScore { w, mu: vec![0.0; n], sd: vec![1.0; n], cuts: vec![0.2, 0.3, 0.4, 0.5] });
        let with = |a: f64, b: f64| {
            let mut x = pred(0.3, 3);
            x.p = vec![0.001; 120];
            x.p[0] = a;
            x.p[1] = b;
            x
        };
        for (a, b, star) in [(0.15, 0.0, 1), (0.25, 0.0, 2), (0.2, 0.12, 3), (0.3, 0.12, 4), (0.4, 0.2, 5)] {
            let mut x = with(a, b);
            pr.restar(&mut x, "予選", 24, 7, None);
            assert_eq!(x.star, star, "{a} {b}");
        }
        // 厳選のないレースは、元の★にかかわらず★1
        let mut x = pred(0.3, 4);
        x.p = vec![0.01; 120];
        pr.restar(&mut x, "予選", 24, 7, None);
        assert_eq!(x.star, 1);
        // 表がなければ、確率から付けた★のまま
        pr.pick_score = None;
        let mut x = with(0.4, 0.2);
        pr.restar(&mut x, "予選", 24, 7, None);
        assert_eq!(x.star, 3);
        assert_eq!(race_type("準優勝戦"), "準優");
    }

    #[test]
    fn pick_features_have_the_documented_layout() {
        let mut x = pred(0.3, 4);
        x.p = vec![0.001; 120];
        x.p[0] = 0.3; // 1-2-3: 頭は 1 号艇
        x.p[119] = 0.2; // 6-5-4: 頭は 6 号艇
        let f = pick_features(&x, "準優勝戦", 3, 12).unwrap();
        assert_eq!(f.len(), 1 + 7 + 24 + 12 + 5);
        assert!((f[1] - 0.5).abs() < 1e-9 && (f[2] - 0.3).abs() < 1e-9 && f[3] == 2.0);
        assert!((f[4] - 0.5).abs() < 1e-9 && (f[5] - 0.5).abs() < 1e-9);
        assert!((f[6] - (0.5 + 0.002)).abs() < 1e-9 && f[7] == 4.0);
        assert_eq!(f[8 + 2], 1.0); // 場 3
        assert_eq!(f[8 + 24 + 11], 1.0); // 12R
        assert_eq!(f[8 + 24 + 12 + 1], 1.0); // 準優
        x.p = vec![0.01; 120];
        assert!(pick_features(&x, "予選", 3, 1).is_none());
    }
}
