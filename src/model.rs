//! Previous-day trifecta model: stage-wise conditional logits for 1st, 2nd and 3rd place.
use crate::data::{Race, Racer, Table};
use serde::Deserialize;
use std::collections::HashMap;

pub const NF: usize = 71;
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
    pub stars: HashMap<String, HashMap<String, StarStat>>,
}

pub fn params() -> Params {
    serde_json::from_str(include_str!("../model/params.json")).expect("params.json")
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

fn rclass(name: &str) -> i32 {
    for (k, v) in [("優勝", 0), ("準優", 1), ("ドリーム", 2), ("選抜", 2), ("特選", 2), ("特賞", 2), ("予選", 3)] {
        if name.contains(k) {
            return v;
        }
    }
    4
}

fn truthy(x: Option<f64>) -> Option<f64> {
    x.filter(|v| *v != 0.0)
}

/// Feature rows for the six boats (the order the weights were trained with).
/// `table`: grades and counts from days before `ymd` (None: plain meeting, no history).
pub fn features(race: &Race, fan: &HashMap<u32, Racer>, ymd: &str, table: Option<&Table>) -> Option<[[f64; NF]; 6]> {
    if !race.complete() {
        return None;
    }
    let boats: Vec<_> = race.boats.iter().map(|b| b.clone().unwrap()).collect();
    let mnw = boats.iter().map(|b| b.nw).sum::<f64>() / 6.0;
    let rc = rclass(&race.name);
    let empty = Table::default();
    let tb = table.unwrap_or(&empty);
    let gr = tb.grade(ymd, race.venue);
    let top = gr == "SG" || gr == "G1";
    let women = gr == "Lady" || gr == "Venus";
    let rookie = gr == "Rookie";
    let mut rows = [[0.0; NF]; 6];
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
        rows[j].copy_from_slice(&r);
    }
    Some(rows)
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct Prediction {
    pub p: Vec<f64>,      // 120 trifectas
    pub top3: [f64; 6],   // P(boat finishes in the top 3)
    pub four: Vec<usize>, // boat indices 0..6
    pub line: Vec<usize>, // combo indices, probability order
    pub p_line: f64,
    pub p_box: f64,
    pub star: u8,
}

pub fn predict(pr: &Params, perms: &[[usize; 3]], x: &[[f64; NF]; 6]) -> Prediction {
    let mut e = [[0.0f64; 6]; 3];
    for s in 0..3 {
        let mut u = [0.0; 6];
        for j in 0..6 {
            u[j] = (0..NF).map(|k| (x[j][k] - pr.mu[k]) / pr.sd[k] * pr.w[s][k]).sum();
        }
        let m = u.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        for j in 0..6 {
            e[s][j] = (u[j] - m).exp();
        }
    }
    let s0: f64 = e[0].iter().sum();
    let s1: f64 = e[1].iter().sum();
    let s2: f64 = e[2].iter().sum();
    let p: Vec<f64> = perms
        .iter()
        .map(|&[a, b, c]| e[0][a] / s0 * e[1][b] / (s1 - e[1][a]) * e[2][c] / (s2 - e[2][a] - e[2][b]))
        .collect();
    select(pr, perms, p, &[])
}

/// Four boats, main line and confidence from trifecta probabilities. Boats in `scratched` are treated as
/// non-starters: their combos are dropped and the rest renormalised (bets on them are refunded).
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
    let mut inside: Vec<usize> = (0..120).filter(|&i| perms[i].iter().all(|j| four.contains(j))).collect();
    let p_box: f64 = inside.iter().map(|&i| p[i]).sum();
    inside.sort_by(|&a, &b| p[b].partial_cmp(&p[a]).unwrap().then(a.cmp(&b)));
    let line: Vec<usize> = inside[..6.min(inside.len())].to_vec();
    let p_line: f64 = line.iter().map(|&i| p[i]).sum();
    let star = 1 + pr.cuts.iter().filter(|&&c| c <= p_line).count() as u8;
    Prediction { p, top3, four, line, p_line, p_box, star }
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
