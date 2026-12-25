//! 起動の画面。夜のレース場を 6 艇が走り抜け、通ったあとに題が現れ、続けて版を出す。絵は scripts/cg.rs で描いたもの。
use crate::bgm::Bgm;
use crate::board;
use crate::ui::*;
use ab_glyph::{point, Font, PxScale, ScaleFont};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// 画面を閉じるまでの秒。
pub const LEN: f32 = 3.8;
/// 先頭の艇の速さ(px/秒)。
const SPEED: f32 = 340.0;
/// 艇の絵の、横、縦、大に対する割合、しぶきの粒の数。大・中・小の順。
const SIZES: [(usize, usize, f32, i32); 3] = [(112, 44, 1.0, 260), (86, 35, 23.0 / 30.0, 170), (64, 26, 17.0 / 30.0, 100)];
/// 1〜6 号艇の、絵の大きさの番号、水面の高さ、先頭からの遅れ(px)。1 号艇が手前の先頭で、外の艇ほど奥の後ろ。
const LINEUP: [(usize, i32, f32); 6] = [(0, 161, 0.0), (0, 152, 82.0), (1, 144, 150.0), (1, 137, 214.0), (2, 131, 264.0), (2, 125, 312.0)];
/// 題の左上と、絵の大きさ。
const LOGO: (i32, i32) = (14, 4);
const LW: usize = 296;
const LH: usize = 56;
/// 水平線。
const HORIZON: usize = 117;

/// 題の絵。1 画素は、色と濃さ。
fn logo(t: &Text) -> &'static Vec<(u16, f32)> {
    static L: OnceLock<Vec<(u16, f32)>> = OnceLock::new();
    L.get_or_init(|| {
        // 3 倍の大きさで字の形を作り、太らせて右へ傾け、縮める
        const K: usize = 3;
        let (w, h) = (LW * K, LH * K);
        let mut ink = vec![0u8; w * h]; // 0 なし、1 前半の字、2 後半の字
        let size = PxScale::from(56.0 * K as f32);
        let sf = t.font.as_scaled(size);
        let base = 41.0 * K as f32;
        let full: f32 = "KyoteiMania".chars().map(|c| sf.h_advance(t.font.glyph_id(c)) + 2.0 * K as f32).sum();
        let squeeze = (LW as f32 - 24.0) * K as f32 / full;
        let mut x = 6.0 * K as f32;
        for (i, c) in "KyoteiMania".chars().enumerate() {
            let id = t.font.glyph_id(c);
            if let Some(o) = t.font.outline_glyph(id.with_scale_and_position(size, point(0.0, base))) {
                let bb = o.px_bounds();
                o.draw(|gx, gy, a| {
                    if a < 0.5 {
                        return;
                    }
                    let (px, py) = (bb.min.x + gx as f32, bb.min.y + gy as f32);
                    let cx = x + px * squeeze + (base - py) * 0.22;
                    let r = 1.35 * K as f32;
                    let n = r.ceil() as i32;
                    for dy in -n..=n {
                        for dx in -n..=n {
                            let (qx, qy) = (cx as i32 + dx, py as i32 + dy);
                            if ((dx * dx + dy * dy) as f32) <= r * r && qx >= 0 && qy >= 0 && (qx as usize) < w && (qy as usize) < h {
                                ink[qy as usize * w + qx as usize] = if i < 6 { 1 } else { 2 };
                            }
                        }
                    }
                });
            }
            x += (sf.h_advance(id) + 2.0 * K as f32) * squeeze;
        }
        // 縮めながら色を付ける: 字は上が明るく、中ほどに水平線のような境。まわりは濃紺の縁
        let mut out = vec![(0u16, 0.0f32); LW * LH];
        let near = |x: usize, y: usize, r: i32| -> bool {
            (-r..=r).step_by(2).any(|dy| (-r..=r).step_by(2).any(|dx| {
                let (qx, qy) = (x as i32 + dx, y as i32 + dy);
                dx * dx + dy * dy <= r * r && qx >= 0 && qy >= 0 && (qx as usize) < w && (qy as usize) < h && ink[qy as usize * w + qx as usize] > 0
            }))
        };
        for y in 0..LH {
            let v = ((y as f32 - 4.0) / 38.0).clamp(0.0, 1.0);
            for x in 0..LW {
                let (mut face, mut edge, mut kind) = (0, 0, 1);
                for s in 0..K * K {
                    let (sx, sy) = (x * K + s % K, y * K + s / K);
                    let k = ink[sy * w + sx];
                    if k > 0 {
                        (face, kind) = (face + 1, k);
                    } else if near(sx, sy, 2 * K as i32) {
                        edge += 1;
                    }
                }
                if face + edge == 0 {
                    continue;
                }
                let mix = |a: [f32; 3], b: [f32; 3], k: f32| -> [f32; 3] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k) };
                let col = match (kind, v < 0.52) {
                    (1, true) => mix([255.0, 255.0, 255.0], [120.0, 200.0, 255.0], v / 0.52),
                    (1, false) => mix([20.0, 80.0, 190.0], [150.0, 230.0, 255.0], (v - 0.52) / 0.48),
                    (_, true) => mix([255.0, 252.0, 215.0], [255.0, 205.0, 40.0], v / 0.52),
                    (_, false) => mix([205.0, 70.0, 10.0], [255.0, 225.0, 90.0], (v - 0.52) / 0.48),
                };
                let n = (K * K) as f32;
                let c = mix([6.0, 12.0, 40.0], col, face as f32 / (face + edge) as f32);
                out[y * LW + x] = (rgb(c[0] as u8, c[1] as u8, c[2] as u8), (face + edge) as f32 / n);
            }
        }
        out
    })
}

fn boats() -> &'static Vec<u8> {
    static P: OnceLock<Vec<u8>> = OnceLock::new();
    P.get_or_init(|| board::unpack_gz(include_bytes!("../model/title_boats.gz")))
}

fn noise(a: i32, b: i32) -> f32 {
    let h = (a.wrapping_mul(374_761_393) ^ b.wrapping_mul(668_265_263)) as u32;
    let h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

/// 右へ走る艇。`x` は絵の左端、`y` は水面の高さ。後ろに、水しぶきと白い航跡を引く。
fn runner(fb: &mut Fb, x: f32, y: i32, no: usize, size: usize, secs: f32) {
    let (w, h, k, count) = SIZES[size];
    const FOAM: u16 = rgb(232, 242, 252);
    let stern = x + 9.0 * k;
    // 航跡: 後ろほど広く、薄い
    let tail = 190.0 * k;
    for i in 0..tail as i32 {
        let b = i as f32 / tail;
        let half = (2.0 + 6.0 * b) * k;
        for dy in -(half as i32)..=half as i32 {
            let n = noise((stern as i32 - i) / 2, y + dy);
            fb.blend(stern as i32 - i, y + 1 + dy, FOAM, (1.0 - b) * (0.25 + 0.6 * n) * if n > 0.35 { 1.0 } else { 0.35 });
        }
    }
    // しぶき: 艇の後ろへ弧を描いて飛ぶ粒
    for i in 0..count {
        let (r1, r2, r3) = (noise(i, 1), noise(i, 2), noise(i, 3));
        let life = (secs * 2.6 + r1).fract();
        let px = stern - (4.0 + 78.0 * life * (0.5 + 0.7 * r2)) * k;
        let py = y as f32 - (34.0 * (0.35 + 0.65 * r3)) * k * 4.0 * life * (1.0 - life);
        let a = (1.0 - life) * 0.75;
        let s = if size < 2 && r2 > 0.45 { 2 } else { 1 };
        for q in 0..s * s {
            fb.blend(px as i32 + q % s, py as i32 + q / s, FOAM, a);
        }
    }
    // 艇
    let (r, g, b) = unpack(BOAT[no].0);
    let skip: usize = SIZES[..size].iter().map(|s| s.0 * s.1 * 3).sum();
    let img = &boats()[skip..][..w * h * 3];
    let bob = ((secs * 21.0).sin() * 1.2 * k).round() as i32;
    for (i, p) in img.chunks(3).enumerate().filter(|(_, p)| p[2] > 0) {
        let c = |v: f32| (p[0] as f32 + p[1] as f32 * v / 255.0).min(255.0) as u8;
        fb.blend(x as i32 + (i % w) as i32, y - h as i32 + 5 + (i / w) as i32 + bob, rgb(c(r), c(g), c(b)), p[2] as f32 / 255.0);
    }
    // 艇首が切る波
    for i in 0..(46.0 * k * k) as i32 {
        let (r1, r2) = (noise(i, 7), noise(i, 8));
        let life = (secs * 4.0 + r1).fract();
        fb.blend((x + (w as f32 - 22.0 * k) - 46.0 * k * life) as i32, y - (7.0 * k * r2 * (1.0 - life)) as i32, FOAM, 0.8 * (1.0 - life));
    }
}

/// `secs` は艇が走り出してからの秒、`sway` は水面をゆらす秒。
pub fn draw(fb: &mut Fb, t: &Text, secs: f32, sway: f32) {
    static BACK: OnceLock<Vec<u16>> = OnceLock::new();
    let back = BACK.get_or_init(|| board::unpack_rgb565(include_bytes!("../model/title_bg.gz")));
    for y in 0..fb.h.min(170) {
        // 水面は、行ごとに少しゆらす
        let shift = if y > HORIZON { (1.4 * (y as f32 * 0.8 + sway * 3.0).sin()).round() as i32 } else { 0 };
        for x in 0..fb.w.min(320) {
            fb.buf[y * fb.stride + x] = back[y * 320 + (x as i32 + shift).clamp(0, 319) as usize];
        }
    }
    // 先頭の艇の後ろの端。題は、ここまで現れる
    let front = -(SIZES[0].0 as f32) + secs * SPEED;
    let shown = front + 30.0;
    for (i, &(c, a)) in logo(t).iter().enumerate().filter(|(_, p)| p.1 > 0.0) {
        let (x, y) = (LOGO.0 + (i % LW) as i32, LOGO.1 + (i / LW) as i32);
        let k = ((shown - x as f32) / 26.0).clamp(0.0, 1.0);
        if k <= 0.0 {
            continue;
        }
        fb.blend(x, y, c, a * k);
        // 現れる境目と、そのあとに 1 度走る光
        let glint = 1.0 - ((x + y) as f32 - (secs - 2.5) * 620.0).abs() / 16.0;
        let flash = (1.0 - k).max(glint * 0.8);
        if flash > 0.0 {
            fb.blend(x, y, rgb(255, 255, 255), a * k * flash);
        }
    }
    // 題の下の、6 艇の色の線
    for (i, (c, _)) in BOAT.iter().enumerate() {
        for y in 0..3 {
            let (a, b) = (24 + i as i32 * 45 - y, 24 + (i as i32 + 1) * 45 - 3 - y);
            for x in a..b.min(shown as i32) {
                fb.blend(x, 58 + y, *c, 0.95);
            }
        }
    }
    // 版
    let k = ((secs - 1.25) / 0.35).clamp(0.0, 1.0);
    if k > 0.0 {
        let ver = concat!("Ver. ", env!("CARGO_PKG_VERSION"));
        let (w, x) = (t.width(ver, 15.0), 292.0 - t.width(ver, 15.0));
        let slide = (1.0 - k) * (1.0 - k) * 24.0;
        for y in 64..81 {
            for dx in 0..w as i32 + 16 {
                fb.blend((x + slide) as i32 - 8 + dx, y, rgb(6, 12, 40), 0.62 * k);
            }
        }
        t.draw(fb, x + slide, 61.0, ver, 15.0, FG);
    }
    // 奥の艇から順に描く
    for (no, &(size, y, late)) in LINEUP.iter().enumerate().rev() {
        let x = front - late;
        if x < fb.w as f32 + 200.0 && x > -(SIZES[size].0 as f32) {
            runner(fb, x, y, no, size, secs + no as f32 * 0.37);
        }
    }
}

/// 起動の画面を出す。どれかのキーを押すと、すぐに終わる。
/// 曲があれば、流れ始めるまで艇のいない水面を見せ(長くても `WAIT` 秒)、曲に合わせて艇を走らせる。余韻は、次の画面まで残る。
pub fn play(fb: &mut Fb, t: &Text, keys: &mut Keys, music: Option<Bgm>, stop: impl Fn() -> bool) {
    const WAIT: f32 = 1.5;
    let open = Instant::now();
    let mut start = None;
    loop {
        if stop() || !keys.poll().is_empty() {
            if let Some(m) = &music {
                m.stop();
            }
            return;
        }
        let at = Instant::now();
        if start.is_none() && (open.elapsed().as_secs_f32() > WAIT || music.as_ref().is_none_or(|m| m.flowing())) {
            start = Some(at);
        }
        let secs = start.map_or(0.0, |s| s.elapsed().as_secs_f32());
        if secs >= LEN {
            return;
        }
        draw(fb, t, secs, open.elapsed().as_secs_f32());
        fb.flush();
        std::thread::sleep(Duration::from_millis(33).saturating_sub(at.elapsed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_have_the_expected_size() {
        assert_eq!(board::unpack_rgb565(include_bytes!("../model/title_bg.gz")).len(), 320 * 170);
        assert_eq!(boats().len(), SIZES.iter().map(|s| s.0 * s.1 * 3).sum::<usize>());
    }

    #[test]
    fn the_boats_have_left_and_the_title_stays_at_the_end() {
        let Some(t) = std::env::var("KYOTEI_FONT").ok().and_then(|f| Text::load_from(&f)).or_else(Text::load) else { return };
        let mut fb = Fb { file: std::fs::File::open("/dev/null").unwrap(), w: 320, h: 170, stride: 320, buf: vec![0; 320 * 170] };
        // どの時刻でも描ける
        for k in 0..40 {
            draw(&mut fb, &t, k as f32 * 0.1, 0.0);
        }
        draw(&mut fb, &t, LEN, 0.0);
        assert!(LINEUP.iter().all(|&(size, _, late)| LEN * SPEED - SIZES[0].0 as f32 - late > 320.0 + 200.0 * SIZES[size].2), "どの艇も、航跡まで画面の外");
        let ink: Vec<usize> = logo(&t).iter().enumerate().filter(|(_, p)| p.1 > 0.9).map(|(i, _)| i).collect();
        assert!(ink.len() > 3000);
        assert!(ink.iter().all(|i| i % LW < LW - 1 && i / LW < LH - 1), "題は、絵の枠からはみ出さない");
    }
}
