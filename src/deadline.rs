//! 公式のレース一覧にある、最新の締切予定時刻。番組表の時刻は前日の予定で、当日に進行が遅れるとずれる。
//! 1 場につき 1 ページ(その場の全レースの時刻が載っている)を、ふつうのブラウザと同じヘッダで取る。

use regex::Regex;
use std::sync::OnceLock;

pub fn url(ymd: &str, venue: u32) -> String {
    format!("https://www.boatrace.jp/owpc/pc/race/racelist?rno=1&jcd={venue:02}&hd={ymd}")
}

/// ページの「締切予定時刻」の行から、時刻を左から順に(1R から)取り出す。行がなければ None。
pub fn parse(html: &str) -> Option<Vec<String>> {
    static ROW: OnceLock<Regex> = OnceLock::new();
    static TD: OnceLock<Regex> = OnceLock::new();
    let row = ROW.get_or_init(|| Regex::new(r"(?s)締切予定時刻</td>(.*?)</tr>").expect("regex"));
    let td = TD.get_or_init(|| Regex::new(r">\s*(\d{1,2}:\d{2})\s*</td>").expect("regex"));
    let body = row.captures(html)?.get(1)?.as_str();
    let times: Vec<String> = td.captures_iter(body).map(|c| c[1].to_string()).collect();
    if times.is_empty() {
        None
    } else {
        Some(times)
    }
}

/// 1 ページだけ取って、時刻を返す(間隔は呼ぶ側で守る)。
pub fn fetch(ymd: &str, venue: u32) -> Result<Vec<String>, String> {
    let mut args: Vec<String> = ["-sSL", "--compressed", "--connect-timeout", "10", "--max-time", "25", "--max-filesize", "2097152"].iter().map(|s| s.to_string()).collect();
    for h in crate::before::browser_headers(ymd, venue, 1) {
        args.push("-H".into());
        args.push(h);
    }
    args.push("-f".into());
    args.push(url(ymd, venue));
    let out = std::process::Command::new("curl").args(&args).output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(crate::data::fetch_error(out.status.code(), &String::from_utf8_lossy(&out.stderr)));
    }
    let html = String::from_utf8_lossy(&out.stdout);
    parse(&html).ok_or_else(|| if crate::data::is_race_page(&html, ymd, venue, 1) { "締切予定時刻が読めませんでした" } else { crate::data::MAINTENANCE }.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 公式のページと同じ作りの、作った例(時刻は作り物)。
    fn page(times: &[&str]) -> String {
        let tds: String = times.iter().map(|t| format!("<td class=\" \">{t}</td>\n")).collect();
        format!("<table><thead><tr><th>1R</th></tr></thead><tbody><tr><td class=\"is-fs14\" colspan=\"2\">締切予定時刻</td>\n{tds}</tr></tbody></table>")
    }

    #[test]
    fn reads_the_deadlines_in_race_order() {
        let t = parse(&page(&["10:23", "10:52", "11:19"])).expect("times");
        assert_eq!(t, vec!["10:23", "10:52", "11:19"]);
    }

    #[test]
    fn a_page_without_the_row_is_not_read() {
        assert!(parse("<html>出走表</html>").is_none());
        assert!(parse(&page(&[])).is_none());
    }
}
