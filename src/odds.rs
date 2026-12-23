//! 締切前の 3 連単オッズ(買う直前に 1 回だけ読む。保存しない)と、確定のオッズの予想。
//! 期待値 EV = 確率(補正後) × 予想した確定のオッズ。
use regex::Regex;
use serde::Deserialize;

/// 確定のオッズの式: log(確定のオッズ) = log(締切前のオッズ) + beta0 + Σ beta_k × (項目_k − mu_k) / sd_k。
/// 項目: log オッズ、その 2 乗、レースの中の人気の順位 / 120、レースの 1/オッズ の合計、確率のずれ g = log p − log q、g × log オッズ。
#[allow(dead_code)]
#[derive(Deserialize, Clone)]
pub struct Drift {
    pub version: String,
    pub mu: Vec<f64>,
    pub sd: Vec<f64>,
    pub beta: Vec<f64>,
}

pub fn drift() -> &'static Drift {
    static D: std::sync::OnceLock<Drift> = std::sync::OnceLock::new();
    D.get_or_init(|| serde_json::from_str(include_str!("../model/odds_drift.json")).expect("odds_drift.json"))
}

pub fn url(ymd: &str, venue: u32, rno: u32) -> String {
    format!("https://www.boatrace.jp/owpc/pc/race/odds3t?rno={rno}&jcd={venue:02}&hd={ymd}")
}

/// 公式の 3 連単オッズのページから、120 通りのオッズ(`perms` の順。欠場などでオッズのない買い目は None)。
/// 表は 1 着の艇ごとに 1 列(6 列)、各列に 2・3 着の 20 通り(2 着、3 着の小さい順)。oddsPoint のセルが 120 個、行ごとに 6 個ずつ並ぶ。
pub fn parse(html: &str, perms: &[[usize; 3]]) -> Option<Vec<Option<f64>>> {
    let re = Regex::new(r#"<td class="oddsPoint[^"]*">([^<]*)</td>"#).unwrap();
    let cells: Vec<String> = re.captures_iter(html).map(|c| c[1].trim().replace(',', "")).collect();
    if cells.len() != 120 {
        return None;
    }
    let mut out = vec![None; perms.len()];
    for row in 0..20 {
        for col in 0..6 {
            let rest: Vec<usize> = (0..6).filter(|&b| b != col).collect();
            let combos: Vec<(usize, usize)> = rest.iter().flat_map(|&s| rest.iter().filter(move |&&t| t != s).map(move |&t| (s, t))).collect();
            let (s, t) = combos[row];
            if let Some(i) = perms.iter().position(|p| *p == [col, s, t]) {
                out[i] = cells[row * 6 + col].parse::<f64>().ok().filter(|v| *v > 0.0);
            }
        }
    }
    Some(out)
}

/// 予想した確定のオッズ(120 通り)。オッズのそろわないレースは None。`p` は補正後の確率(合計 1)。
pub fn predicted_final(odds: &[Option<f64>], p: &[f64]) -> Option<Vec<f64>> {
    let o: Vec<f64> = odds.iter().copied().collect::<Option<Vec<f64>>>()?;
    let d = drift();
    let n = o.len();
    let inv: f64 = o.iter().map(|v| 1.0 / v).sum();
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&a, &b| o[a].partial_cmp(&o[b]).unwrap().then(a.cmp(&b)));
    let mut rank = vec![0.0; n];
    for (r, &i) in idx.iter().enumerate() {
        rank[i] = r as f64 / 120.0;
    }
    Some(
        (0..n)
            .map(|i| {
                let ls = o[i].ln();
                let q = (1.0 / o[i]) / inv;
                let g = p[i].max(1e-12).ln() - q.ln();
                let x = [ls, ls * ls, rank[i], inv, g, g * ls];
                // 学習の範囲から大きく外れた値(1/オッズ の合計など)で、予想が飛ばないように ±4 で止める
                let y: f64 = d.beta[0] + (0..6).map(|k| d.beta[k + 1] * ((x[k] - d.mu[k]) / d.sd[k]).clamp(-4.0, 4.0)).sum::<f64>();
                (ls + y).exp()
            })
            .collect(),
    )
}

/// 厳選の買い目の EV(確率 × 予想した確定のオッズ)の高いほう。厳選がない・オッズがそろわないときは None。
pub fn pick_ev(p: &crate::model::Prediction, odds: &[Option<f64>]) -> Option<f64> {
    let f = predicted_final(odds, &p.p)?;
    crate::model::picks(p).iter().map(|&i| p.p[i] * f[i]).fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(values: &[f64]) -> String {
        values.iter().map(|v| format!("<td class=\"oddsPoint\">{v:.1}</td>")).collect()
    }

    /// セルの並び(行ごとに 1〜6 着の列)を、1-2-3 などの買い目に正しく割り当てる。
    #[test]
    fn cells_are_mapped_to_the_combinations() {
        let perms = crate::model::perms();
        // セル k の値 = k + 1
        let html = page(&(0..120).map(|k| k as f64 + 1.0).collect::<Vec<_>>());
        let o = parse(&html, &perms).unwrap();
        let at = |a: usize, b: usize, c: usize| o[perms.iter().position(|p| *p == [a - 1, b - 1, c - 1]).unwrap()].unwrap();
        assert_eq!(at(1, 2, 3), 1.0); // 1 行目・1 列目
        assert_eq!(at(2, 1, 3), 2.0); // 1 行目・2 列目
        assert_eq!(at(1, 2, 4), 7.0); // 2 行目・1 列目
        assert_eq!(at(6, 5, 4), 120.0); // 20 行目・6 列目
        assert!(parse("<td class=\"oddsPoint\">1.0</td>", &perms).is_none());
    }

    /// 確定のオッズの予想が、基準の計算結果と一致するか(KM_ODDS_PARITY: 基準の JSON)。
    #[test]
    #[ignore]
    fn the_predicted_final_odds_match_reference_values() {
        let Ok(path) = std::env::var("KM_ODDS_PARITY") else { return };
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let perms = crate::model::perms();
        let html = std::fs::read_to_string(v["html"].as_str().unwrap()).unwrap();
        let o = parse(&html, &perms).unwrap();
        let p: Vec<f64> = v["p"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let f = predicted_final(&o, &p).unwrap();
        let want: Vec<f64> = v["final"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let worst = f.iter().zip(&want).map(|(a, b)| (a / b - 1.0).abs()).fold(0.0, f64::max);
        eprintln!("相対差の最大 {worst:e}");
        assert!(worst < 1e-9);
    }
}
