//! 夜のレース場の飾り。水面の背景、電光掲示板の見出し、選択中の行の艇と航跡、番号旗、大時計。
use crate::board;
use crate::ui::*;
use std::sync::OnceLock;

/// 夜の水の色。
const NIGHT: u16 = rgb(4, 14, 34);
const FOAM: u16 = rgb(215, 235, 250);

/// 紺の地の上で読める、控えめな文字の色。
pub const PALE: u16 = rgb(155, 172, 192);

/// 女子の選手の印の色。
pub const PINK: u16 = rgb(255, 150, 195);

/// 左の、艇を置く欄の幅。一覧の文字はこの右から始める。
pub const LANE: f32 = 16.0;

/// 夜の水面。文字が読めるよう、水面の絵をごく薄く出す。
pub fn night(fb: &mut Fb) {
    static PIC: OnceLock<Vec<u16>> = OnceLock::new();
    let pic = PIC.get_or_init(|| {
        let old = fb.buf.clone();
        fb.clear(NIGHT);
        board::water(fb, 0, 16, 138, 0.0);
        for y in 16..154 {
            for x in 0..fb.w as i32 {
                fb.blend(x, y, NIGHT, 0.72);
            }
        }
        std::mem::replace(&mut fb.buf, old)
    });
    fb.buf.copy_from_slice(pic);
    fb.rect(0, 154, fb.w as i32, 16, rgb(2, 8, 20));
    fb.rect(0, 153, fb.w as i32, 1, rgb(40, 80, 115));
}

/// 電光掲示板の地と、下の縁の 6 艇の色の線。
pub fn header_board(fb: &mut Fb) {
    let w = fb.w as i32;
    fb.rect(0, 0, w, 16, rgb(8, 8, 12));
    for y in (1..15).step_by(3) {
        for x in (1..w).step_by(3) {
            fb.rect(x, y, 1, 1, rgb(32, 28, 24));
        }
    }
    for (i, (c, _)) in BOAT.iter().enumerate() {
        let (a, b) = (w * i as i32 / 6, w * (i as i32 + 1) / 6);
        fb.rect(a, 15, b - a, 2, *c);
    }
}

/// 選択中の行: 明るい水面、左の艇、右へ伸びる航跡。
pub fn selected(fb: &mut Fb, y: i32, h: i32) {
    let w = fb.w as i32;
    for yy in y..y + h {
        for x in 0..w {
            fb.blend(x, yy, rgb(24, 84, 150), 0.85);
        }
    }
    // 航跡は、行の上下の縁に沿って伸び、艇から離れるほど薄くなる(文字には重ねない)
    for x in 0..w {
        let a = 0.9 * (1.0 - x as f32 / w as f32).powf(1.3);
        fb.blend(x, y, FOAM, a * 0.6);
        fb.blend(x, y + h - 1, FOAM, a);
        // 縁の内側に、とぎれとぎれの泡
        if x % 7 < 4 {
            fb.blend(x, y + h - 2, FOAM, a * 0.35);
        }
    }
    small_boat(fb, 1, y + (h - 11) / 2);
}

/// 左へ走る艇を横から見た小さな絵(14 × 11)。
fn small_boat(fb: &mut Fb, x: i32, y: i32) {
    const PIC: [&str; 11] = [
        "....rrrr......",
        "...rrrrrr.....",
        "...kkkrrr.....",
        "...kkrrrr.....",
        "....bbbbb.....",
        "...bbbbbbb.gg.",
        "..wbbkbbbbwggg",
        ".wwwwwwwwwwwgg",
        "wwwrrrrrrrrww.",
        ".wwwwwwwwwwwff",
        "..ffffffffffff",
    ];
    for (j, row) in PIC.iter().enumerate() {
        for (i, p) in row.bytes().enumerate() {
            let c = match p {
                b'w' => rgb(245, 248, 250),
                b'r' => rgb(225, 45, 45),
                b'k' => rgb(20, 24, 34),
                b'b' => rgb(250, 190, 40),
                b'g' => rgb(120, 130, 140),
                b'f' => FOAM,
                _ => continue,
            };
            fb.rect(x + i as i32, y + j as i32, 1, 1, c);
        }
    }
}

/// ページの印: `n` 個の小さな四角。今のページだけ明るくする。
pub fn pages(fb: &mut Fb, x: i32, y: i32, now: usize, n: usize) {
    for i in 0..n {
        fb.rect(x + i as i32 * 8, y, 5, 5, if i == now { FG } else { rgb(60, 85, 115) });
    }
}

/// 待っている間の絵: 1 艇がターンマークを左回りに回り続ける。下に `msg` を出す。`secs` は経過した秒。
pub fn waiting(fb: &mut Fb, t: &Text, msg: &str, secs: f32) {
    const LAP: f32 = 2.4;
    let (cx, cy, rx, ry) = (fb.w as f32 / 2.0, 74.0, 38.0, 22.0);
    let now = (secs / LAP).fract() * std::f32::consts::TAU;
    let at = |a: f32| (cx + rx * a.cos(), cy - ry * a.sin());
    let ship = |fb: &mut Fb| {
        board::wake(fb, |k| at(now - 0.25 - 1.6 * k));
        let (x, y) = at(now);
        board::boat(fb, x, y, (ry * now.cos()).atan2(-rx * now.sin()), 0);
    };
    // 奥(上半分)を走る間は、ターンマークの後ろを通る
    let behind = now.sin() > 0.0;
    if behind {
        ship(fb);
    }
    board::mark(fb, cx as i32, cy as i32 + 8);
    if !behind {
        ship(fb);
    }
    t.draw(fb, cx - t.width(msg, 14.0) / 2.0, 118.0, msg, 14.0, FG);
}

/// 艇の番号旗(幅 14、高さ 14)。左に竿、右の端に切れ込み。
pub fn flag(fb: &mut Fb, t: &Text, x: i32, y: i32, boat: u32) {
    if !(1..=6).contains(&boat) {
        return;
    }
    let (bg, fg) = BOAT[boat as usize - 1];
    fb.rect(x, y, 1, 14, rgb(190, 200, 210));
    for j in 0..12i32 {
        // 右の端は、中央ほど深く切れ込む
        let w = 11 + ((2 * j - 11).abs() / 4).min(2);
        fb.rect(x + 1, y + j, w, 1, bg);
        if boat == 2 {
            fb.rect(x + w, y + j, 1, 1, DIM);
        }
    }
    if boat == 2 {
        fb.rect(x + 1, y, 13, 1, DIM);
        fb.rect(x + 1, y + 11, 13, 1, DIM);
    }
    let s = boat.to_string();
    t.draw(fb, x as f32 + 1.0 + (11.0 - t.width(&s, 12.0)) / 2.0, y as f32 - 1.8, &s, 12.0, fg);
}

/// 大時計の小さな絵(直径 13)。針は、締切までの残りの分を指す。
pub fn clock(fb: &mut Fb, x: i32, y: i32, left_min: f32) {
    let (cx, cy) = (x as f32 + 6.0, y as f32 + 6.0);
    for yy in 0..13 {
        for xx in 0..13 {
            let d = (xx as f32 - 6.0).hypot(yy as f32 - 6.0);
            let c = if d > 5.0 { HI } else { rgb(12, 12, 16) };
            fb.blend(x + xx, y + yy, c, (6.9 - d).clamp(0.0, 1.0));
        }
    }
    let a = left_min / 60.0 * std::f32::consts::TAU;
    for i in 0..=8 {
        let r = i as f32 * 0.5;
        fb.blend((cx - a.sin() * r).round() as i32, (cy - a.cos() * r).round() as i32, FG, 1.0);
    }
}

/// 出走表の 1 行の地: 左の端に艇の色の帯、下に罫線。`strong` は、予想の 4 艇。
pub fn entry_row(fb: &mut Fb, y: i32, w: i32, h: i32, boat: usize, strong: bool) {
    for yy in y..y + h {
        for x in 0..w {
            fb.blend(x, yy, if strong { rgb(26, 70, 120) } else { rgb(2, 8, 20) }, 0.7);
        }
    }
    fb.rect(0, y + h - 1, w, 1, rgb(36, 62, 92));
    fb.rect(0, y, 4, h - 1, BOAT[boat].0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_waiting_boat_goes_around_the_mark() {
        let Some(t) = std::env::var("KYOTEI_FONT").ok().and_then(|f| Text::load_from(&f)).or_else(Text::load) else { return };
        let shot = |secs: f32| {
            let mut fb = Fb { file: std::fs::File::open("/dev/null").unwrap(), w: 320, h: 170, stride: 320, buf: vec![0; 320 * 170] };
            waiting(&mut fb, &t, "", secs);
            fb.buf
        };
        assert!(shot(0.0) == shot(2.4), "1 周で元の位置に戻る");
        assert!(shot(0.0) != shot(0.6));
    }

    #[test]
    fn the_background_stays_dark_enough_for_white_text() {
        let mut fb = Fb { file: std::fs::File::open("/dev/null").unwrap(), w: 320, h: 170, stride: 320, buf: vec![0; 320 * 170] };
        night(&mut fb);
        let first = fb.buf.clone();
        assert!(first.iter().all(|&c| { let (r, g, b) = unpack(c); 0.3 * r + 0.6 * g + 0.1 * b < 80.0 }));
        // 前の絵が残っていても、同じ背景になる
        fb.clear(FG);
        night(&mut fb);
        assert!(fb.buf == first);
    }
}
