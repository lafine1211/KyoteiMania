//! 展開を上から見せる画面(展開ボード、予想ゲームの再生、スタート勝負の水面)の絵。水面・艇・ターンマークは scripts/cg.rs で描いたもの。
use crate::ui::*;
use std::sync::OnceLock;

/// 水面の絵の高さと、画面での上端。
const WATER_H: usize = 138;
const WATER_Y: i32 = 16;
/// 艇の絵の 1 辺と、向きの数。
const SIDE: usize = 32;
const DIRS: usize = 32;
/// ターンマークの絵の幅。底の中心は、左から 14、上から 26。
const MARK_W: usize = 28;

pub fn unpack_gz(gz: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut b = vec![];
    let _ = flate2::read::GzDecoder::new(gz).read_to_end(&mut b);
    b
}

/// gzip で固めた RGB565 の絵。
pub fn unpack_rgb565(gz: &[u8]) -> Vec<u16> {
    unpack_gz(gz).chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

fn pieces() -> &'static Vec<u8> {
    static P: OnceLock<Vec<u8>> = OnceLock::new();
    P.get_or_init(|| unpack_gz(include_bytes!("../model/board_pieces.gz")))
}

/// 画面の `left` から右、`top` から高さ `h` の範囲に、水面を描く。`secs` を進めると、水面がゆらぐ。
pub fn water(fb: &mut Fb, left: i32, top: i32, h: i32, secs: f32) {
    static WATER: OnceLock<Vec<u16>> = OnceLock::new();
    let w = WATER.get_or_init(|| unpack_rgb565(include_bytes!("../model/board_water.gz")));
    for y in top.max(WATER_Y)..(top + h).min(WATER_Y + WATER_H as i32) {
        let row = (y - WATER_Y) as usize * 320;
        let shift = (1.6 * (y as f32 * 0.45 + secs * 2.4).sin()).round() as i32;
        for x in left.max(0) as usize..fb.w.min(320) {
            let from = (x as i32 + shift).clamp(0, 319) as usize;
            fb.buf[y as usize * fb.stride + x] = w[row + from];
        }
    }
}

/// 白い航跡。`at` は、艇からの離れ(0 が艇のすぐ後ろ、1 が消える所)から画面の位置を返す。
pub fn wake(fb: &mut Fb, at: impl Fn(f32) -> (f32, f32)) {
    const N: i32 = 34;
    for i in 0..N {
        let k = i as f32 / N as f32;
        let ((x, y), (nx, ny)) = (at(k), at(k + 0.06));
        let len = (nx - x).hypot(ny - y).max(0.01);
        // 進む向きに直角。後ろほど、左右に開いて薄くなる
        let (ux, uy) = (-(ny - y) / len, (nx - x) / len);
        let wide = 1.2 + 3.2 * k;
        for s in [-1.0, 0.0, 1.0f32] {
            let a = if s == 0.0 { 0.55 * (1.0 - k * 1.6).max(0.0) } else { 0.42 * (1.0 - k) };
            soft_dot(fb, x + ux * wide * s, y + uy * wide * s, a);
        }
    }
}

/// 画素の間の位置にも置ける、白い点。
fn soft_dot(fb: &mut Fb, x: f32, y: f32, a: f32) {
    let (x0, y0) = (x.floor(), y.floor());
    let (u, v) = (x - x0, y - y0);
    for (dx, dy, k) in [(0, 0, (1.0 - u) * (1.0 - v)), (1, 0, u * (1.0 - v)), (0, 1, (1.0 - u) * v), (1, 1, u * v)] {
        fb.blend(x0 as i32 + dx, y0 as i32 + dy, rgb(225, 238, 248), a * k);
    }
}

/// 艇。(x, y) は艇の中心、`ang` は進む向き(ラジアン。右が 0、画面で左回り)。
pub fn boat(fb: &mut Fb, x: f32, y: f32, ang: f32, no: usize) {
    let k = (ang / std::f32::consts::TAU * DIRS as f32).round().rem_euclid(DIRS as f32) as usize % DIRS;
    let img = &pieces()[k * SIDE * SIDE * 3..][..SIDE * SIDE * 3];
    let (r, g, b) = unpack(BOAT[no].0);
    let (x0, y0) = (x.round() as i32 - SIDE as i32 / 2, y.round() as i32 - SIDE as i32 / 2);
    for (i, p) in img.chunks(3).enumerate().filter(|(_, p)| p[2] > 0) {
        let c = |v: f32| (p[0] as f32 + p[1] as f32 * v / 255.0).min(255.0) as u8;
        fb.blend(x0 + (i % SIDE) as i32, y0 + (i / SIDE) as i32, rgb(c(r), c(g), c(b)), p[2] as f32 / 255.0);
    }
}

/// 右向きの艇を、艇首の先が `nose` の 1 つ左の画素に来るように描く。`y` は艇の中心、`trail` は航跡の長さ。
pub fn boat_to(fb: &mut Fb, nose: f32, y: f32, no: usize, trail: f32) {
    static REACH: OnceLock<i32> = OnceLock::new();
    // 絵の中心から艇首までの画素の数(濃さが半分より濃い、いちばん右の列)
    let reach = *REACH.get_or_init(|| {
        let right = (0..SIDE * SIDE).filter(|i| pieces()[i * 3 + 2] > 127).map(|i| i % SIDE).max().unwrap_or(SIDE / 2);
        right as i32 + 1 - SIDE as i32 / 2
    });
    let x = nose.round() - reach as f32;
    if trail > 0.5 {
        wake(fb, |k| (x - 9.0 - trail * k, y + 1.0));
    }
    boat(fb, x, y, 0.0, no);
}

/// `left` より左を変えずに描く(隣の欄に、艇や航跡がはみ出さないようにする)。
pub fn keep_left(fb: &mut Fb, left: usize, f: impl FnOnce(&mut Fb)) {
    let old: Vec<u16> = fb.buf.chunks(fb.stride).flat_map(|r| r[..left].to_vec()).collect();
    f(fb);
    let stride = fb.stride;
    fb.buf.chunks_mut(stride).zip(old.chunks(left)).for_each(|(r, o)| r[..left].copy_from_slice(o));
}

/// 艇番の小さな札。(x, y) は札の中心。
pub fn number(fb: &mut Fb, t: &Text, x: f32, y: f32, no: usize) {
    let (bg, fg) = BOAT[no];
    let (x0, y0) = (x.round() as i32 - 4, y.round() as i32 - 5);
    for yy in -1..11 {
        for xx in -1..10 {
            let out = xx < 0 || yy < 0 || xx > 8 || yy > 9;
            fb.blend(x0 + xx, y0 + yy, if out { rgb(10, 24, 40) } else { bg }, if out { 0.6 } else { 1.0 });
        }
    }
    let s = (no + 1).to_string();
    t.draw(fb, x0 as f32 + (9.0 - t.width(&s, 10.0)) / 2.0, y0 as f32 - 2.0, &s, 10.0, fg);
}

/// ターンマーク。(x, y) は底の中心。
pub fn mark(fb: &mut Fb, x: i32, y: i32) {
    let img = &pieces()[DIRS * SIDE * SIDE * 3..];
    for (i, p) in img.chunks(4).enumerate() {
        fb.blend(x - 14 + (i % MARK_W) as i32, y - 26 + (i / MARK_W) as i32, rgb(p[0], p[1], p[2]), p[3] as f32 / 255.0);
    }
}

/// 文字や札の下に敷く、半透明の暗い帯。
pub fn shade(fb: &mut Fb, x: i32, y: i32, w: i32, h: i32, a: f32) {
    for yy in y..y + h {
        for xx in x..x + w {
            fb.blend(xx, yy, BG, a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_have_the_expected_size_and_boats_face_their_heading() {
        assert_eq!(unpack_rgb565(include_bytes!("../model/board_water.gz")).len(), 320 * WATER_H);
        assert_eq!(pieces().len(), DIRS * SIDE * SIDE * 3 + MARK_W * 32 * 4);
        // 絵の横と縦の広がり: 右向きは横長、上向きは縦長
        let span = |k: usize| {
            let img = &pieces()[k * SIDE * SIDE * 3..][..SIDE * SIDE * 3];
            let on: Vec<(usize, usize)> = (0..SIDE * SIDE).filter(|i| img[i * 3 + 2] > 127).map(|i| (i % SIDE, i / SIDE)).collect();
            let f = |g: fn(&(usize, usize)) -> usize| on.iter().map(g).max().unwrap() - on.iter().map(g).min().unwrap() + 1;
            (f(|p| p.0), f(|p| p.1))
        };
        let ((w, h), (w8, h8)) = (span(0), span(DIRS / 4));
        // 艇首の先が、指定した所にちょうど来る(スタート勝負の判定の見え方に関わる)
        let mut fb = Fb { file: std::fs::File::open("/dev/null").unwrap(), w: 320, h: 170, stride: 320, buf: vec![0; 320 * 170] };
        keep_left(&mut fb, 95, |fb| boat_to(fb, 120.0, 80.0, 0, 20.0));
        let bright: Vec<usize> = (0..320 * 170).filter(|&i| unpack(fb.buf[i]).0 > 90.0).map(|i| i % 320).collect();
        assert_eq!(bright.iter().max(), Some(&119));
        assert!((0..320 * 170).all(|i| i % 320 >= 95 || fb.buf[i] == 0), "左の欄は変わらない");
        assert!(w > h + 4 && h8 > w8 && w < SIDE && h8 < SIDE, "{w}x{h} {w8}x{h8}");
    }
}
