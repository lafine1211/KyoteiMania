//! 展開の確率: 1 着になる艇と決まり手(逃げ・差し・まくり・まくり差し・その他)の組ごとの確率。
//! 直前版の項目(118 個)を直前版の重みと同じ平均・標準偏差で標準化し、進入コースの 0/1(6 個)と場の 0/1(24 個)と、
//! 内側の隣の艇(進入コースが 1 つ内の艇)の標準化した項目(118 個、1 コースの艇は 0)を足して、
//! 決まり手ごとの重みで得点にし、ありうる組だけで softmax にする。逃げは 1 コースの艇だけ、差し・まくり・まくり差しは
//! 2〜6 コースの艇だけ、その他(抜き・恵まれ)はどの艇にも置く。
//! 2 着と 3 着は、展開の 8 組ごとの重みで出す。2 着は 1 着の艇とのコースの差を、3 着は 1 着・2 着の艇とのコースの差も使う。

use serde::Deserialize;
use std::sync::OnceLock;

use crate::model::{params_direct, NF, NX};

/// 決まり手の数と名前(KIM の先頭 5 つと同じ並び。その他は「抜き」の位置に置く)。
pub const NK: usize = 5;

/// 段 2 の組の数。
pub const NG: usize = 8;

#[derive(Deserialize)]
struct DevParams {
    w1: Vec<Vec<f64>>,
    w2: Vec<Vec<f64>>,
    w3: Vec<Vec<f64>>,
}

fn params() -> &'static DevParams {
    static P: OnceLock<DevParams> = OnceLock::new();
    P.get_or_init(|| serde_json::from_str(include_str!("../model/dev_params.json")).expect("model/dev_params.json"))
}

/// コース c(1〜6)の艇が、決まり手 k で 1 着になりうるか。
pub fn allowed(c: usize, k: usize) -> bool {
    match k {
        0 => c == 1,
        1..=3 => c >= 2,
        _ => true,
    }
}

/// 段 2 の、1 着の艇とのコースの差の列の数。
const NR: usize = 10;

/// コースの差 d(−5〜−1、+1〜+5)の列(0〜9)。0 やそれより離れた差は None。
fn rel_index(d: i64) -> Option<usize> {
    match d {
        -5..=-1 => Some((d + 5) as usize),
        1..=5 => Some((d + 4) as usize),
        _ => None,
    }
}

/// 段 2 の組。0 逃げ、1・2 差し(2・3 / 4〜6 コース)、3・4 まくり、5・6 まくり差し、7 その他。
pub fn group(k: usize, c: usize) -> usize {
    match k {
        0 => 0,
        1..=3 => 1 + 2 * (k - 1) + usize::from(c > 3),
        _ => 7,
    }
}

/// 1 レースの展開の予想。
#[derive(Clone, Debug, Default)]
pub struct Dev {
    /// (1 着の艇, 決まり手)の確率([艇][決まり手]、合計 1)
    pub p: [[f64; NK]; 6],
    /// 段 2 の組ごとの 2 着の強さと、3 着の強さ(どちらも exp の値)
    e2: [[f64; 6]; NG],
    /// 段 2 の組ごとの、1 着の艇とのコースの差(−5〜−1、+1〜+5)による 2 着の強さの倍率(exp の値)
    r2: [[f64; NR]; NG],
    /// 段 3 の組ごとの 3 着の強さ(exp の値)と、1 着・2 着の艇とのコースの差による倍率
    e3: [[f64; 6]; NG],
    r3a: [[f64; NR]; NG],
    r3b: [[f64; NR]; NG],
    course: [usize; 6],
    absent: [bool; 6],
}

impl Dev {
    /// 艇 w が決まり手 k で 1 着のとき、(2 着の艇, 3 着の艇)の割合([2 着][3 着]、合計 1)。
    pub fn after(&self, w: usize, k: usize) -> [[f64; 6]; 6] {
        let g = group(k, self.course[w].clamp(1, 6));
        let live = |j: usize| j != w && !self.absent[j];
        let cw = self.course[w] as i64;
        let e2: [f64; 6] = std::array::from_fn(|j| match rel_index(self.course[j] as i64 - cw) {
            Some(i) => self.e2[g][j] * self.r2[g][i],
            None => self.e2[g][j],
        });
        let s2: f64 = (0..6).filter(|&j| live(j)).map(|j| e2[j]).sum();
        let mut out = [[0.0; 6]; 6];
        for j in (0..6).filter(|&j| live(j)) {
            let cj = self.course[j] as i64;
            let e3: [f64; 6] = std::array::from_fn(|l| {
                let mut v = self.e3[g][l];
                if let Some(i) = rel_index(self.course[l] as i64 - cw) {
                    v *= self.r3a[g][i];
                }
                if let Some(i) = rel_index(self.course[l] as i64 - cj) {
                    v *= self.r3b[g][i];
                }
                v
            });
            let s3: f64 = (0..6).filter(|&l| live(l) && l != j).map(|l| e3[l]).sum();
            for l in (0..6).filter(|&l| live(l) && l != j) {
                out[j][l] = e2[j] / s2 * e3[l] / s3;
            }
        }
        out
    }

    /// 3 連単 120 通り(`perms` の並び)の確率(試験で使う)。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn trifecta(&self, perms: &[[usize; 3]]) -> Vec<f64> {
        let mut t = vec![0.0; perms.len()];
        for w in 0..6 {
            for k in 0..NK {
                if self.p[w][k] <= 0.0 {
                    continue;
                }
                let a = self.after(w, k);
                for (i, c) in perms.iter().enumerate() {
                    if c[0] == w {
                        t[i] += self.p[w][k] * a[c[1]][c[2]];
                    }
                }
            }
        }
        t
    }
}

/// 場の数(場の 0/1 の列の数)。
const NV: usize = 24;

/// 展開の予想。`get(j, k)` は艇 j の直前版の項目 k(0..NF+NX)。`venue` は場の番号(1〜24。ほかの値なら場の定数を足さない)。
/// `absent` の艇は、どの着にも置かない。
pub fn predict(get: &dyn Fn(usize, usize) -> f64, venue: usize, course: &[usize; 6], absent: &[usize]) -> Dev {
    let pr = params_direct();
    let w = &params().w1;
    let nf = NF + NX;
    let z: Vec<Vec<f64>> = (0..6).map(|j| (0..nf).map(|k| (get(j, k) - pr.mu[k]) / pr.sd[k]).collect()).collect();
    let dot = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(x, y)| x * y).sum() };
    let exps = |u: [f64; 6]| -> [f64; 6] {
        let m = u.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        u.map(|v| (v - m).exp())
    };
    let mut e2 = [[0.0; 6]; NG];
    for (g, row) in e2.iter_mut().enumerate() {
        *row = exps(std::array::from_fn(|j| dot(&z[j], &params().w2[g][..nf])));
    }
    let r2: [[f64; NR]; NG] = std::array::from_fn(|g| std::array::from_fn(|i| params().w2[g].get(nf + i).map_or(1.0, |v| v.exp())));
    let w3 = &params().w3;
    let mut e3 = [[0.0; 6]; NG];
    for (g, row) in e3.iter_mut().enumerate() {
        *row = exps(std::array::from_fn(|j| dot(&z[j], &w3[g][..nf])));
    }
    let r3a: [[f64; NR]; NG] = std::array::from_fn(|g| std::array::from_fn(|i| w3[g][nf + i].exp()));
    let r3b: [[f64; NR]; NG] = std::array::from_fn(|g| std::array::from_fn(|i| w3[g][nf + NR + i].exp()));
    let mut ab = [false; 6];
    for &j in absent {
        ab[j] = true;
    }
    // 進入コース c の艇の番号(内側の隣の艇を引くため。欠場の艇も、学習と同じくそのまま使う)
    let mut inner_of = [None; 6];
    for (j, &c) in course.iter().enumerate() {
        if (1..=6).contains(&c) {
            inner_of[c - 1] = Some(j);
        }
    }
    let z_all = &z;
    let mut u = [[f64::NEG_INFINITY; NK]; 6];
    let mut top = f64::NEG_INFINITY;
    for j in 0..6 {
        if ab[j] {
            continue;
        }
        let c = course[j].clamp(1, 6);
        let z = &z[j];
        for k in 0..NK {
            if !allowed(c, k) {
                continue;
            }
            let v = if (1..=NV).contains(&venue) { w[k][nf + 6 + venue - 1] } else { 0.0 };
            let inner = if c > 1 { inner_of[c - 2].map(|i| dot(&z_all[i], &w[k][nf + 6 + NV..])).unwrap_or(0.0) } else { 0.0 };
            let s: f64 = z.iter().zip(&w[k][..nf]).map(|(a, b)| a * b).sum::<f64>() + w[k][nf + c - 1] + v + inner;
            u[j][k] = s;
            top = top.max(s);
        }
    }
    let mut p = [[0.0; NK]; 6];
    let mut tot = 0.0;
    for j in 0..6 {
        for k in 0..NK {
            if u[j][k].is_finite() {
                p[j][k] = (u[j][k] - top).exp();
                tot += p[j][k];
            }
        }
    }
    if tot > 0.0 {
        for row in p.iter_mut() {
            for v in row.iter_mut() {
                *v /= tot;
            }
        }
    }
    Dev { p, e2, r2, e3, r3a, r3b, course: *course, absent: ab }
}

/// 直前版の予想と同じ項目(前日までの `x` と、展示のあとの `ex`)から出す。
pub fn of_direct(x: &[[f64; NF]; 6], ex: &[[f64; NX]; 6], venue: usize, course: &[usize; 6], absent: &[usize]) -> Dev {
    predict(&|j, k| if k < NF { x[j][k] } else { ex[j][k - NF] }, venue, course, absent)
}

/// 決まり手ごとの割合(艇を足し合わせたもの)。
pub fn by_kimarite(p: &[[f64; NK]; 6]) -> [f64; NK] {
    std::array::from_fn(|k| p.iter().map(|r| r[k]).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// どの項目も、学習のときの平均の値の艇がそろったレース。
    fn average() -> ([[f64; NF]; 6], [[f64; NX]; 6]) {
        let mu = &params_direct().mu;
        (std::array::from_fn(|_| mu[..NF].try_into().unwrap()), std::array::from_fn(|_| mu[NF..NF + NX].try_into().unwrap()))
    }

    #[test]
    fn the_weights_fit_the_direct_features_and_the_combinations_add_up() {
        assert_eq!(params().w1.len(), NK);
        assert!(params().w1.iter().all(|r| r.len() == 2 * (NF + NX) + 6 + NV));
        assert_eq!(params().w2.len(), NG);
        assert!(params().w2.iter().all(|r| r.len() == NF + NX + NR));
        assert_eq!(params().w3.len(), NG);
        assert!(params().w3.iter().all(|r| r.len() == NF + NX + 2 * NR));
        let (x, ex) = average();
        let d = of_direct(&x, &ex, 1, &[1, 2, 3, 4, 5, 6], &[]);
        let tot: f64 = d.p.iter().flatten().sum();
        assert!((tot - 1.0).abs() < 1e-9);
        // 逃げは 1 コースの艇だけ、差し・まくり・まくり差しは 2〜6 コースの艇だけ
        assert!((1..6).all(|j| d.p[j][0] == 0.0));
        assert!((1..4).all(|k| d.p[0][k] == 0.0));
        // どの決まり手の割合も 0 と 1 の間(確率の大きさそのものは、実際のレースの照らし合わせ dev_parity で確かめる。
        // 項目にはコースに結びついたもの(1 コースでの勝率など)があり、6 艇とも平均の値のレースは実際にはない形なので、ここでは見ない)
        let k = by_kimarite(&d.p);
        assert!(k.iter().all(|&v| v > 0.0 && v < 1.0), "{k:?}");
        // 展開ごとの 2・3 着の割合は合計 1、3 連単も合計 1
        let a = d.after(0, 0);
        assert!((a.iter().flatten().sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(a[0].iter().all(|&v| v == 0.0) && a.iter().all(|r| r[0] == 0.0));
        let perms = crate::model::perms();
        assert!((d.trifecta(&perms).iter().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn an_absent_boat_never_places_and_the_course_moves_the_escape() {
        let x = [[0.0; NF]; 6];
        let ex = [[0.0; NX]; 6];
        let d = of_direct(&x, &ex, 1, &[1, 2, 3, 4, 5, 6], &[2]);
        assert!(d.p[2].iter().all(|&v| v == 0.0));
        assert!((d.p.iter().flatten().sum::<f64>() - 1.0).abs() < 1e-9);
        let a = d.after(0, 0);
        assert!(a[2].iter().all(|&v| v == 0.0) && a.iter().all(|r| r[2] == 0.0));
        assert!((a.iter().flatten().sum::<f64>() - 1.0).abs() < 1e-9);
        // 2号艇が 1 コースに入れば、逃げるのは 2号艇
        let q = of_direct(&x, &ex, 1, &[2, 1, 3, 4, 5, 6], &[]);
        assert!(q.p[1][0] > 0.0 && q.p[0][0] == 0.0);
    }

    #[test]
    fn the_inner_boat_changes_how_the_next_boat_wins() {
        // 1 コースの艇の項目だけを変えると、2 コースの艇の差しとまくりの比が変わる(内側の艇の項目)
        let (mut x, ex) = average();
        let c = [1, 2, 3, 4, 5, 6];
        let a = of_direct(&x, &ex, 1, &c, &[]);
        for (k, v) in x[0].iter_mut().enumerate() {
            *v += params_direct().sd[k];
        }
        let b = of_direct(&x, &ex, 1, &c, &[]);
        let (ra, rb) = (a.p[1][1] / a.p[1][2], b.p[1][1] / b.p[1][2]);
        assert!((ra - rb).abs() > 1e-6, "{ra} {rb}");
        assert!((b.p.iter().flatten().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_venue_shifts_the_kimarite() {
        // 戸田(2)はまくりが多く、福岡(22)はまくり差しが少ない
        let (x, ex) = average();
        let c = [1, 2, 3, 4, 5, 6];
        let toda = by_kimarite(&of_direct(&x, &ex, 2, &c, &[]).p);
        let fukuoka = by_kimarite(&of_direct(&x, &ex, 22, &c, &[]).p);
        let none = by_kimarite(&of_direct(&x, &ex, 0, &c, &[]).p);
        assert!(toda[2] > none[2], "{toda:?} {none:?}");
        assert!(fukuoka[3] < none[3], "{fukuoka:?} {none:?}");
        assert!((none.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_course_gap_to_the_winner_has_its_own_column() {
        assert_eq!((rel_index(-5), rel_index(-1), rel_index(1), rel_index(5)), (Some(0), Some(4), Some(5), Some(9)));
        assert_eq!((rel_index(0), rel_index(6), rel_index(-6)), (None, None, None));
        // まくり 4〜6 コースの組では、まくった艇のすぐ外の艇が 2 着に続きやすい
        assert!(params().w2[4][NF + NX + 5] > params().w2[4][NF + NX + 4]);
        // 3 着も同じ組で、まくった艇の外の艇が続きやすく、内の艇は残りにくい
        assert!(params().w3[4][NF + NX + 6] > params().w3[4][NF + NX + 4]);
    }

    #[test]
    fn the_second_place_groups_follow_the_kimarite_and_the_course() {
        assert_eq!(group(0, 1), 0);
        assert_eq!((group(1, 2), group(1, 3), group(1, 4), group(1, 6)), (1, 1, 2, 2));
        assert_eq!((group(2, 3), group(2, 5)), (3, 4));
        assert_eq!((group(3, 2), group(3, 4)), (5, 6));
        assert_eq!((group(4, 1), group(4, 6)), (7, 7));
    }

    /// 展開の確率と 3 連単の確率が、基準の計算結果と一致するか。手で動かす: KM_DEV_PARITY=<JSON> cargo test --release dev_parity -- --ignored --nocapture
    #[test]
    #[ignore]
    fn dev_parity_with_reference_values() {
        let Ok(path) = std::env::var("KM_DEV_PARITY") else { return };
        let rows: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let perms = crate::model::perms();
        let (mut worst, mut worst_t): (f64, f64) = (0.0, 0.0);
        for r in &rows {
            let xs: Vec<Vec<f64>> = r["x"].as_array().unwrap().iter().map(|b| b.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()).collect();
            let course: [usize; 6] = std::array::from_fn(|j| r["course"][j].as_u64().unwrap() as usize);
            let venue = r["venue"].as_u64().unwrap() as usize;
            let d = predict(&|j, k| xs[j][k], venue, &course, &[]);
            for j in 0..6 {
                for k in 0..NK {
                    worst = worst.max((d.p[j][k] - r["p"][j][k].as_f64().unwrap()).abs());
                }
            }
            for (i, v) in d.trifecta(&perms).iter().enumerate() {
                worst_t = worst_t.max((v - r["tri"][i].as_f64().unwrap()).abs());
            }
        }
        eprintln!("{} レース、展開の確率の差の最大 {worst:e}、3 連単の確率の差の最大 {worst_t:e}", rows.len());
        assert!(worst < 1e-6 && worst_t < 1e-6, "{worst} {worst_t}");
    }
}
