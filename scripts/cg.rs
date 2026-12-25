//! 画面の CG(ナイターのボートレース場)を描く。アプリには、描いた結果だけを入れる。同じ場面の部品と光で描く。
//!   rustc -O -o cg scripts/cg.rs
//!   ./cg menu 10  | gzip -9 -n > model/menu_bg.gz      ゲームのメニューの背景(320×170 の RGB565)
//!   ./cg water 6  | gzip -9 -n > model/board_water.gz  展開を見せる画面の水面(320×138 の RGB565)
//!   ./cg pieces 8 | gzip -9 -n > model/board_pieces.gz 斜め上から見た艇(32 方向)とターンマーク(形式は draw_pieces)
//!   ./cg title 10 | gzip -9 -n > model/title_bg.gz     起動の画面の背景(320×170 の RGB565)
//!   ./cg side 10  | gzip -9 -n > model/title_boats.gz  真横から見た艇の、大・中・小(形式は draw_side)
//! 2 つ目の引数は、1 画素あたりの光線の数の平方根。
use std::io::Write;
use std::ops::{Add, Mul, Sub};

const W: usize = 320;
const H: usize = 170;

#[derive(Clone, Copy, Debug)]
struct V(f64, f64, f64);
impl Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        V(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
}
impl Sub for V {
    type Output = V;
    fn sub(self, o: V) -> V {
        V(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
}
impl Mul<f64> for V {
    type Output = V;
    fn mul(self, k: f64) -> V {
        V(self.0 * k, self.1 * k, self.2 * k)
    }
}
impl V {
    fn dot(self, o: V) -> f64 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    fn len(self) -> f64 {
        self.dot(self).sqrt()
    }
    fn unit(self) -> V {
        self * (1.0 / self.len())
    }
    fn mul(self, o: V) -> V {
        V(self.0 * o.0, self.1 * o.1, self.2 * o.2)
    }
    fn mix(self, o: V, k: f64) -> V {
        self * (1.0 - k) + o * k
    }
}

fn step(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn hash(x: f64, y: f64, z: f64) -> f64 {
    let v = (x * 127.1 + y * 311.7 + z * 74.7).sin() * 43758.5453;
    v - v.floor()
}
/// なめらかな雑音(0〜1)。
fn noise(p: V) -> f64 {
    let (i, j, k) = (p.0.floor(), p.1.floor(), p.2.floor());
    let s = |t: f64| t * t * (3.0 - 2.0 * t);
    let (u, v, w) = (s(p.0 - i), s(p.1 - j), s(p.2 - k));
    let l = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let c = |a: f64, b: f64, d: f64| hash(i + a, j + b, k + d);
    l(
        l(l(c(0., 0., 0.), c(1., 0., 0.), u), l(c(0., 1., 0.), c(1., 1., 0.), u), v),
        l(l(c(0., 0., 1.), c(1., 0., 1.), u), l(c(0., 1., 1.), c(1., 1., 1.), u), v),
        w,
    )
}
fn fbm(p: V) -> f64 {
    let (mut a, mut s, mut q) = (0.5, 0.0, p);
    for _ in 0..4 {
        s += a * noise(q);
        q = q * 2.03 + V(3.1, 1.7, 9.2);
        a *= 0.5;
    }
    s
}

// ---------- 場面 ----------
// x は右、y は上、z は奥(m)。水面は y = 0。

#[derive(Clone, Copy, PartialEq)]
enum Mat {
    Hull(usize),
    Cowl(usize),
    Suit(usize),
    Helmet(usize),
    Engine,
    Mark,
    Float,
    Stand,
    Roof,
    Pole,
    Clock,
}

/// 艇: 番号(0〜5)、位置、進む向き(x–z 平面の角度。0 で右)、内への傾き。
#[derive(Clone, Copy)]
struct Boat {
    no: usize,
    x: f64,
    z: f64,
    dir: f64,
    bank: f64,
}
// ターンマークを左回りに旋回し、手前へ向かってくる
const BOATS: [Boat; 3] = [
    Boat { no: 0, x: 2.05, z: 9.6, dir: 5.02, bank: 0.30 },
    Boat { no: 3, x: 0.55, z: 12.6, dir: 4.80, bank: 0.26 },
    Boat { no: 2, x: 2.75, z: 17.2, dir: 4.45, bank: 0.20 },
];
const MARK: V = V(5.9, 0.0, 13.6);
/// 1〜6 号艇の色。あとの 2 つは、艇番の色をあとから塗るための黒と白。
const COLOR: [V; 8] = [V(0.92, 0.92, 0.92), V(0.03, 0.03, 0.03), V(0.85, 0.05, 0.04), V(0.03, 0.16, 0.78), V(0.95, 0.75, 0.02), V(0.03, 0.5, 0.12), V(0.0, 0.0, 0.0), V(1.0, 1.0, 1.0)];

fn bx(p: V, h: V) -> f64 {
    let q = V(p.0.abs() - h.0, p.1.abs() - h.1, p.2.abs() - h.2);
    V(q.0.max(0.0), q.1.max(0.0), q.2.max(0.0)).len() + q.0.max(q.1).max(q.2).min(0.0)
}
fn capsule(p: V, a: V, b: V, r: f64) -> f64 {
    let (pa, ba) = (p - a, b - a);
    let h = (pa.dot(ba) / ba.dot(ba)).clamp(0.0, 1.0);
    (pa - ba * h).len() - r
}

/// 艇の座標(前が +x、上が +y、左が +z)に直す。
fn local(b: &Boat, p: V) -> V {
    let q = p - V(b.x, 0.16, b.z);
    let (s, c) = b.dir.sin_cos();
    let q = V(q.0 * c + q.2 * s, q.1, -q.0 * s + q.2 * c);
    // 内(左)へ傾け、艇首を少し上げる
    let (s, c) = b.bank.sin_cos();
    let q = V(q.0, q.1 * c + q.2 * s, -q.1 * s + q.2 * c);
    let (s, c) = 0.10f64.sin_cos();
    V(q.0 * c + q.1 * s, -q.0 * s + q.1 * c, q.2)
}

fn boat_sdf(b: &Boat, p: V) -> (f64, Mat) {
    let far = (p - V(b.x, 0.5, b.z)).len() - 2.6;
    if far > 1.0 {
        return (far, Mat::Hull(b.no));
    }
    let q = local(b, p);
    // 船体: 前へ細くなる
    let taper = 1.0 - 0.62 * step(-0.1, 1.5, q.0);
    let hull = bx(V(q.0, q.1 - 0.02 - 0.10 * step(0.5, 1.5, q.0), q.2), V(1.45, 0.10, 0.62 * taper)) * 0.75 - 0.03;
    let mut best = (hull, Mat::Hull(b.no));
    let mut add = |d: f64, m: Mat| {
        if d < best.0 {
            best = (d, m);
        }
    };
    // 艇番の色のカウル
    let cowl = V((q.0 - 0.35) / 0.85, (q.1 - 0.16) / 0.27, q.2 / 0.40);
    add((cowl.len() - 1.0) * 0.24, Mat::Cowl(b.no));
    // 選手: 前かがみ
    add(capsule(q, V(-0.95, 0.30, 0.05), V(-0.25, 0.62, 0.16), 0.19), Mat::Suit(b.no));
    add(capsule(q, V(-0.30, 0.58, 0.36), V(0.12, 0.38, 0.26), 0.07), Mat::Suit(b.no));
    add(capsule(q, V(-0.30, 0.58, -0.04), V(0.12, 0.38, -0.10), 0.07), Mat::Suit(b.no));
    add((q - V(-0.02, 0.80, 0.20)).len() - 0.17, Mat::Helmet(b.no));
    add(bx(q - V(-1.52, 0.24, 0.0), V(0.13, 0.22, 0.13)) - 0.04, Mat::Engine);
    best
}

/// 描く物。艇とターンマークの絵では、それだけを置く。
#[derive(Clone, Copy)]
enum Only {
    All,
    Nothing,
    Boat(Boat),
    Mark,
    /// 艇とターンマークのないレース場。
    Venue,
}
fn venue_only() -> bool {
    matches!(ONLY.get(), Only::Venue)
}
thread_local! {
    static ONLY: std::cell::Cell<Only> = const { std::cell::Cell::new(Only::All) };
}

fn mark_sdf(p: V) -> (f64, Mat) {
    let q = p - MARK;
    let r = (q.0 * q.0 + q.2 * q.2).sqrt();
    let cone = ((r - 0.50 * (1.0 - (q.1 - 0.22) / 2.1)) * 0.95).max(q.1 - 2.05).max(0.2 - q.1);
    let float = ((r - 0.72).max((q.1 - 0.12).abs() - 0.12)) - 0.03;
    if cone < float { (cone, Mat::Mark) } else { (float, Mat::Float) }
}

fn scene(p: V) -> (f64, Mat) {
    match ONLY.get() {
        Only::All | Only::Venue => {}
        Only::Nothing => return (1e9, Mat::Pole),
        Only::Boat(b) => return boat_sdf(&b, p),
        Only::Mark => return mark_sdf(p),
    }
    let mut best = (1e9, Mat::Pole);
    let mut add = |d: f64, m: Mat| {
        if d < best.0 {
            best = (d, m);
        }
    };
    if !venue_only() {
        for b in &BOATS {
            let (d, m) = boat_sdf(b, p);
            add(d, m);
        }
        let (d, m) = mark_sdf(p);
        add(d, m);
    }
    // スタンド: 段のある観客席、上の階、屋根
    let s = p - V(38.0, 0.0, 92.0);
    let tier = ((s.2 + 8.0) / 1.6).floor().clamp(0.0, 6.0) * 0.9;
    add(bx(s - V(0.0, 1.0 + tier / 2.0, 0.0), V(46.0, 1.0 + tier / 2.0, 8.0)) * 0.6, Mat::Stand);
    add(bx(s - V(0.0, 8.0, 10.0), V(46.0, 8.0, 4.0)), Mat::Stand);
    add(bx(V(s.0, s.1 - 16.6 - 0.10 * (s.2 - 2.0), s.2 - 2.0), V(48.0, 0.35, 12.5)) * 0.95, Mat::Roof);
    let sx = s.0 - (s.0 / 11.5).round().clamp(-4.0, 4.0) * 11.5;
    add(((sx * sx + (s.2 + 6.5).powi(2)).sqrt() - 0.28).max((s.1 - 8.0).abs() - 8.0), Mat::Pole);
    // 大時計: 柱と、丸い盤
    let c = p - V(-1.0, 0.0, 47.0);
    add(bx(c - V(0.0, 1.6, 0.4), V(2.1, 1.6, 0.35)), Mat::Pole);
    let cr = (c.0 * c.0 + (c.1 - 6.0).powi(2)).sqrt();
    add((cr - 3.1).max((c.2).abs() - 0.3), Mat::Clock);
    // 照明の塔
    for x in [-30.0, -13.0, 27.0, 52.0] {
        let q = p - V(x, 0.0, 100.0);
        add(((q.0 * q.0 + q.2 * q.2).sqrt() - 0.35).max(q.1 - 25.0), Mat::Pole);
    }
    best
}

fn normal(p: V, e: f64) -> V {
    let d = |a: V| scene(p + a).0 - scene(p - a).0;
    V(d(V(e, 0., 0.)), d(V(0., e, 0.)), d(V(0., 0., e))).unit()
}

fn march(o: V, d: V, max: f64) -> Option<(f64, Mat)> {
    let mut t = 0.02;
    for _ in 0..260 {
        let (s, m) = scene(o + d * t);
        if s < 0.0006 * (1.0 + t) {
            return Some((t, m));
        }
        t += s * 0.9;
        if t > max {
            break;
        }
    }
    None
}

/// 照明の灯り(塔の上)。
const LAMPS: [V; 4] = [V(-30.0, 26.5, 100.0), V(-13.0, 26.5, 100.0), V(27.0, 26.5, 100.0), V(52.0, 26.5, 100.0)];

fn sky(d: V) -> V {
    let y = d.1.max(0.0);
    // 日の沈んだあと。地平線は橙、上は濃い藍
    let mut c = V(1.05, 0.42, 0.16).mix(V(0.46, 0.17, 0.34), step(0.0, 0.13, y)).mix(V(0.055, 0.075, 0.24), step(0.08, 0.34, y)).mix(V(0.012, 0.022, 0.09), step(0.3, 0.75, y));
    // 雲: 横に長く、下が夕日の色
    let n = fbm(V(d.0 / (y + 0.10) * 0.9, 4.0, d.2 / (y + 0.10) * 2.6));
    let k = step(0.50, 0.72, n) * step(0.03, 0.12, y) * (1.0 - step(0.25, 0.5, y));
    c = c.mix(V(0.62, 0.22, 0.22).mix(V(0.10, 0.08, 0.20), step(0.10, 0.30, y)), k * 0.7);
    // 遠くの山並み
    let a = d.0.atan2(d.2);
    let ridge = 0.028 + 0.030 * noise(V(a * 7.0, 1.0, 0.0)) + 0.010 * noise(V(a * 31.0, 5.0, 0.0));
    if d.1 < ridge {
        c = V(0.035, 0.03, 0.07);
        // 街の灯り
        let (u, v) = ((a * 420.0).floor(), (d.1 * 420.0).floor());
        if d.1 < 0.022 && hash(u, v, 2.0) > 0.86 {
            c = c + V(1.0, 0.72, 0.35) * (0.8 * hash(u, v, 5.0));
        }
    }
    // 星
    let (u, v) = ((a * 260.0).floor(), (d.1 * 260.0).floor());
    if d.1 > 0.27 && hash(u, v, 8.0) > 0.9965 {
        c = c + V(0.7, 0.75, 0.9) * hash(u, v, 9.0);
    }
    c
}

/// 灯りのにじみ。目から見て灯りの近くほど明るい。
fn glow(o: V, d: V, tmax: f64) -> V {
    let mut c = V(0.0, 0.0, 0.0);
    for (i, l) in LAMPS.iter().enumerate() {
        let v = *l - o;
        if v.len() > tmax + 2.0 {
            continue;
        }
        // 横に並んだ灯り 4 つ
        for k in -1..=2 {
            let u = (v + V(k as f64 * 1.5 - 0.75, if i % 2 == 0 { 0.0 } else { 0.2 }, 0.0)).unit();
            let a = (1.0 - u.dot(d)).max(0.0);
            c = c + V(1.0, 0.95, 0.82) * (0.000010 / (a + 0.0000035) + 0.00010 / (a + 0.0008)).min(3.0) * 0.55;
        }
    }
    c
}

fn shade(p: V, d: V, m: Mat, t: f64) -> V {
    let n = normal(p, 0.002 * (1.0 + t * 0.2));
    let mut emit = V(0.0, 0.0, 0.0);
    let mut gloss = 0.25;
    let base = match m {
        Mat::Hull(i) => {
            gloss = 0.6;
            // 小さく見せる絵では、見分けやすいように、甲板にも艇番の色を塗る(縁は白のまま)
            let deck = matches!(ONLY.get(), Only::Boat(_)) && n.1 > 0.8;
            if deck { COLOR[i].mix(V(0.80, 0.80, 0.82), 0.12) } else { V(0.80, 0.80, 0.82) }
        }
        Mat::Cowl(i) => {
            gloss = 0.8;
            COLOR[i]
        }
        Mat::Suit(i) => COLOR[i].mix(V(0.5, 0.5, 0.5), 0.15),
        Mat::Helmet(i) => {
            gloss = 0.9;
            COLOR[i].mix(V(0.95, 0.95, 0.95), 0.25)
        }
        Mat::Engine => V(0.10, 0.10, 0.12),
        Mat::Mark => {
            // 橙と白の縞
            let k = ((p.1 - 0.22) / 0.42).floor() as i32 % 2;
            if k == 0 { V(1.0, 0.24, 0.02) } else { V(0.95, 0.93, 0.90) }
        }
        Mat::Float => V(0.85, 0.85, 0.85),
        Mat::Stand => {
            let s = p - V(38.0, 0.0, 92.0);
            if s.2 > 5.0 {
                // 上の階の窓
                let (u, v) = ((s.0 / 2.3).rem_euclid(1.0), ((s.1 - 6.5) / 2.9).rem_euclid(1.0));
                if s.1 > 6.6 && s.1 < 15.4 && u > 0.10 && v > 0.22 && v < 0.86 {
                    let on = 0.55 + 0.45 * hash((s.0 / 2.3).floor(), ((s.1 - 6.5) / 2.9).floor(), 1.0);
                    emit = V(1.0, 0.70, 0.32) * (0.55 * on);
                }
                V(0.28, 0.29, 0.34)
            } else {
                // 客席と観客
                let c = (((s.0) / 0.55).floor(), (s.1 / 0.45).floor(), (s.2 / 0.8).floor());
                let h = hash(c.0, c.1, c.2);
                let col = match (h * 6.0) as i32 {
                    0 => V(0.8, 0.25, 0.2),
                    1 => V(0.2, 0.35, 0.8),
                    2 => V(0.85, 0.8, 0.7),
                    3 => V(0.2, 0.2, 0.25),
                    4 => V(0.75, 0.6, 0.2),
                    _ => V(0.3, 0.32, 0.38),
                };
                emit = col * 0.16 + V(0.05, 0.04, 0.03);
                col
            }
        }
        Mat::Roof => {
            emit = if n.1 < -0.3 { V(0.62, 0.55, 0.42) } else { V(0.02, 0.03, 0.07) };
            // 屋根の前の縁の灯りの線
            if p.2 < 81.9 {
                emit = V(0.25, 0.65, 1.3);
            }
            V(0.3, 0.32, 0.4)
        }
        Mat::Pole => V(0.16, 0.17, 0.21),
        Mat::Clock => {
            let (x, y) = (p.0 + 1.0, p.1 - 6.0);
            let (r, a) = ((x * x + y * y).sqrt(), x.atan2(y));
            let q = (a / std::f64::consts::TAU * 12.0).rem_euclid(1.0);
            let near = (q - 0.5).abs() > 0.5 - 0.20 * step(1.9, 2.9, r);
            if n.2 < -0.5 && r > 2.05 && r < 2.85 && near {
                emit = V(1.25, 0.95, 0.05);
            }
            // 針: 真上の白と、左向きの黄
            if n.2 < -0.5 && x.abs() < 0.13 * (1.0 - y / 3.0) + 0.05 && y > -0.4 && y < 2.2 {
                emit = V(1.0, 1.0, 1.0);
            }
            if n.2 < -0.5 && y.abs() < 0.24 * (1.0 + x / 3.0) + 0.04 && x < 0.3 && x > -2.2 {
                emit = V(1.3, 1.0, 0.05);
            }
            if r > 2.9 {
                emit = V(0.30, 0.32, 0.36);
            }
            V(0.03, 0.03, 0.035)
        }
    };
    let mut c = emit;
    // 手前の左上からの主な灯りと、奥の照明の塔の逆光、空の明かり
    let key = V(-0.55, 0.72, -0.62).unit();
    let lit = |l: V, col: V, sh: bool| {
        let k = n.dot(l).max(0.0);
        if k <= 0.0 {
            return V(0.0, 0.0, 0.0);
        }
        if sh && t < 60.0 && march(p + n * 0.03, l, 12.0).is_some() {
            return V(0.0, 0.0, 0.0);
        }
        let h = (l - d).unit();
        base.mul(col) * k + col * (gloss * n.dot(h).max(0.0).powf(48.0))
    };
    c = c + lit(key, V(1.25, 1.18, 1.05), true);
    c = c + lit((LAMPS[2] - p).unit(), V(0.75, 0.72, 0.66), true);
    c = c + lit((LAMPS[1] - p).unit(), V(0.55, 0.50, 0.50), true);
    let up = 0.5 + 0.5 * n.1;
    c = c + base.mul(V(0.10, 0.13, 0.30) * up + V(0.16, 0.09, 0.09) * (1.0 - up));
    // 空の映り込み
    let r = d - n * (2.0 * d.dot(n));
    let f = 0.04 + 0.5 * gloss * (1.0 - (-d.dot(n)).max(0.0)).powi(4);
    c + sky(V(r.0, r.1.abs(), r.2)) * f
}

/// 引き波: 艇の後ろに残る白い泡(0〜1)。旋回の道すじに沿う。
fn foam(x: f64, z: f64) -> f64 {
    if venue_only() {
        return 0.0;
    }
    let mut best = 0.0f64;
    for b in &BOATS {
        // 旋回の中心(ターンマーク)のまわりの角度で、後ろの長さを測る
        let (bx, bz) = (b.x - MARK.0, b.z - MARK.2);
        let br = (bx * bx + bz * bz).sqrt();
        let (dx, dz) = (x - MARK.0, z - MARK.2);
        let r = (dx * dx + dz * dz).sqrt();
        // 艇は左回り(上から見て反時計回り)
        let mut a = bz.atan2(bx) - dz.atan2(dx);
        a = a.rem_euclid(std::f64::consts::TAU);
        let back = a * br - 0.9;
        if !(0.0..26.0).contains(&back) || br > 9.0 && back > 18.0 {
            continue;
        }
        let wide = 0.30 + 0.045 * back;
        let off = r - br - 0.035 * back;
        let edge = (-((off.abs() - wide) / (0.16 + 0.02 * back)).powi(2)).exp() * 0.9;
        let mid = (-(off / (wide * 0.8)).powi(2)).exp() * (1.0 - step(1.0, 13.0, back));
        best = best.max((edge * (1.0 - step(8.0, 26.0, back)) + mid).min(1.0));
    }
    // 浮きのまわりの白い波
    let r = ((x - MARK.0).powi(2) + (z - MARK.2).powi(2)).sqrt();
    best = best.max(0.7 * (-((r - 0.95) / 0.14).powi(2)).exp());
    let n = fbm(V(x * 2.6, 0.0, z * 2.6));
    best * step(0.36, 0.72, n + 0.22 * best)
}

fn water_normal(x: f64, z: f64, t: f64) -> V {
    let h = |x: f64, z: f64| {
        0.050 * fbm(V(x * 0.55, 1.0, z * 0.80)) + 0.026 * fbm(V(x * 1.9 + 7.0, 2.0, z * 2.5)) + 0.008 * noise(V(x * 7.0, 3.0, z * 8.0)) + 0.05 * foam(x, z)
    };
    let e = 0.01 + 0.004 * t;
    let k = 1.0 / (1.0 + t * 0.010);
    V((h(x - e, z) - h(x + e, z)) / (2.0 * e) * k, 1.0, (h(x, z - e) - h(x, z + e)) / (2.0 * e) * k).unit()
}

/// 水しぶき: 艇の後ろと外側に上がる霧。光線に沿って濃さを足す。
fn spray(o: V, d: V, tmax: f64) -> (f64, V) {
    if venue_only() {
        return (1.0, V(0.0, 0.0, 0.0));
    }
    let mut thru = 1.0;
    let mut c = V(0.0, 0.0, 0.0);
    let (a, b) = (7.0, tmax.min(32.0));
    let n = 110;
    for i in 0..n {
        let t = a + (b - a) * (i as f64 + 0.5) / n as f64;
        if t > tmax {
            break;
        }
        let p = o + d * t;
        if p.1 < 0.0 || p.1 > 2.6 {
            continue;
        }
        let mut den = 0.0;
        for bo in &BOATS {
            let q = p - V(bo.x, 0.0, bo.z);
            let (s, co) = bo.dir.sin_cos();
            let (f, l) = (q.0 * co + q.2 * s, -q.0 * s + q.2 * co); // 前後、左右(左が正)
            // 後ろへの噴き上がり: 1.6m 後ろから弧を描く
            let back = -f - 1.4;
            if (0.0..5.5).contains(&back) {
                let top = 0.85 * (back / 5.5 * std::f64::consts::PI).sin().max(0.0) + 0.10;
                let w = 0.22 + 0.16 * back;
                den += (-(l / w).powi(2)).exp() * (1.0 - step(top * 0.55, top * 1.1, p.1)) * (1.0 - back / 5.8);
            }
            // 外(右)側へ飛ぶしぶき
            let out = -l - 0.45;
            if (0.0..2.4).contains(&out) && (-2.2..1.0).contains(&f) {
                let top = 0.75 * (out / 2.4 * std::f64::consts::PI).sin() + 0.05;
                den += 0.75 * (1.0 - step(top * 0.5, top * 1.1, p.1)) * (1.0 - out / 2.4) * step(-2.2, -1.2, f) * (1.0 - step(0.0, 1.0, f));
            }
        }
        if den <= 0.001 {
            continue;
        }
        let g = step(0.30, 0.66, fbm(p * 4.6)) * den;
        let ab = 1.0 - (-g * 1.25 * (b - a) / n as f64 * 1.9).exp();
        c = c + V(0.95, 0.97, 1.05).mix(V(0.60, 0.62, 0.85), 1.0 - (p.1 / 0.9).min(1.0)) * (ab * thru);
        thru *= 1.0 - ab;
    }
    (thru, c)
}

fn trace(o: V, d: V) -> V {
    const FAR: f64 = 230.0;
    let hit = march(o, d, FAR);
    let tw = if d.1 < 0.0 { -o.1 / d.1 } else { f64::INFINITY };
    let (c, t) = match hit {
        Some((t, m)) if t < tw => (shade(o + d * t, d, m, t), t),
        _ if tw.is_finite() && tw < 400.0 => {
            let p = o + d * tw;
            let n = water_normal(p.0, p.2, tw);
            let mut r = d - n * (2.0 * d.dot(n));
            r.1 = r.1.abs().max(0.004);
            let r = r.unit();
            let (mut refl, rt) = match march(p + V(0.0, 0.02, 0.0), r, FAR) {
                Some((t2, m)) => (shade(p + r * t2, r, m, t2 + tw), t2),
                None => (sky(r), 1e9),
            };
            refl = refl + glow(p, r, rt);
            let f = 0.03 + 0.97 * (1.0 - (-d.dot(n)).clamp(0.0, 1.0)).powi(5);
            let deep = V(0.008, 0.050, 0.085);
            let mut c = deep.mix(refl, f.min(0.86));
            let fo = foam(p.0, p.2);
            c = c.mix(V(0.72, 0.78, 0.90), fo * 0.85);
            (c, tw)
        }
        _ => (sky(d), 1e9),
    };
    let c = c + glow(o, d, t);
    let (k, s) = spray(o, d, t);
    c * k + s
}

/// 画面の明るさの調子(0〜1)。
fn tone(v: f64, gain: f64) -> f64 {
    let v = v * gain;
    ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0).powf(1.0 / 2.2)
}

/// 行ごとに分けて、並べて描く。`f` は画素の中の点(右、下)の色。
fn render(w: usize, h: usize, ss: usize, only: Only, f: impl Fn(f64, f64) -> [f64; 4] + Sync) -> Vec<[f64; 4]> {
    let mut img = vec![[0.0; 4]; w * h];
    let work = std::sync::Mutex::new(img.chunks_mut(w).enumerate().collect::<Vec<_>>());
    std::thread::scope(|sc| {
        for _ in 0..8 {
            sc.spawn(|| {
                ONLY.set(only);
                loop {
                    let Some((y, row)) = work.lock().unwrap().pop() else { break };
                    for (x, out) in row.iter_mut().enumerate() {
                        for k in 0..ss * ss {
                            let j = |s: f64| hash(x as f64 + s, y as f64, k as f64) / ss as f64;
                            let c = f(x as f64 + (k % ss) as f64 / ss as f64 + j(0.3), y as f64 + (k / ss) as f64 / ss as f64 + j(0.7));
                            // 強い灯りの点で縁がぎざぎざにならないよう、光線ごとに明るさを抑える
                            (0..4).for_each(|i| out[i] += c[i].min(3.0) / (ss * ss) as f64);
                        }
                    }
                }
            });
        }
    });
    img
}

/// RGB565 にする(4×4 の組織的なディザで、縞を目立たなくする)。
fn rgb565(img: &[[f64; 4]], w: usize, gain: f64) -> Vec<u8> {
    const D: [[f64; 4]; 4] = [[0., 8., 2., 10.], [12., 4., 14., 6.], [3., 11., 1., 9.], [15., 7., 13., 5.]];
    img.iter()
        .enumerate()
        .flat_map(|(i, c)| {
            let d = (D[i / w % 4][i % w % 4] + 0.5) / 16.0;
            let q = |v: f64, n: f64| (tone(v, gain) * n + d).floor().min(n) as u16;
            (q(c[0], 31.0) << 11 | q(c[1], 63.0) << 5 | q(c[2], 31.0)).to_le_bytes()
        })
        .collect()
}

fn draw_menu(ss: usize) -> Vec<u8> {
    // 水面に近い目の高さで、ターンマークを右に置く(左はメニューの札が入る)
    view(ss, Only::All, V(-1.6, 1.75, 3.2), V(-1.35, 2.35, 14.0))
}

fn draw_title(ss: usize) -> Vec<u8> {
    // 空を広く取り(題が入る)、手前の水面を艇が横切る
    view(ss, Only::Venue, V(9.0, 2.4, 3.2), V(9.6, 3.8, 14.0))
}

/// `eye` から `to` を見た、画面いっぱいの絵。
fn view(ss: usize, only: Only, eye: V, to: V) -> Vec<u8> {
    let look = (to - eye).unit();
    let right = V(look.2, 0.0, -look.0).unit();
    let up = V(look.1 * right.2, look.2 * right.0 - look.0 * right.2, -look.1 * right.0);
    let up = if up.1 < 0.0 { up * -1.0 } else { up };
    let half = W as f64 / 2.0 * 1.18;
    let img = render(W, H, ss, only, |x, y| {
        let d = (look + right * ((x - W as f64 / 2.0) / half) + up * ((H as f64 / 2.0 - y) / half)).unit();
        let c = trace(eye, d);
        [c.0, c.1, c.2, 1.0]
    });
    rgb565(&img, W, 0.62)
}

/// 斜め上(水面から 52 度)からの、平行な光線。(sx, sy) は画面の右と上(m)。
fn above(sx: f64, sy: f64) -> (V, V) {
    let (s, c) = 52f64.to_radians().sin_cos();
    let d = V(0.0, -s, c);
    (V(sx, c * sy, s * sy) - d * 12.0, d)
}

fn draw_water(ss: usize) -> Vec<u8> {
    let (w, h) = (320, 138);
    let img = render(w, h, ss, Only::Nothing, |x, y| {
        let (o, d) = above((x - 160.0) / 9.0, (69.0 - y) / 9.0);
        let p = o + d * (-o.1 / d.1);
        let n = water_normal(p.0 * 0.62 + 300.0, p.2 * 0.62 + 300.0, 14.0);
        let r = d - n * (2.0 * d.dot(n));
        // 空の映り込みに、照明の細かいきらめきを足す
        let l = V(-0.30, 0.80, 0.52).unit();
        let spark = r.unit().dot(l).max(0.0).powf(140.0) * 0.7;
        let lit = V(0.020, 0.135, 0.215) * (0.75 + 3.2 * (n.2 + 0.4 * n.0)).max(0.25);
        let c = lit + sky(V(r.0, r.1.abs(), r.2).unit()) * 0.25 + V(0.55, 0.62, 0.72) * spark;
        [c.0, c.1, c.2, 1.0]
    });
    rgb565(&img, w, 0.62)
}

/// 艇は、艇番の色をあとから塗れるように、1 画素を「色のない明るさ」「艇番の色を掛ける明るさ」「濃さ」の 3 バイトにする。
/// 32×32 画素を 32 方向(右から左回り)。そのあとに、ターンマークを 28×32 画素、1 画素を赤・緑・青・濃さの 4 バイトで置く。
fn draw_pieces(ss: usize) -> Vec<u8> {
    let byte = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let hit = |o: V, d: V| march(o, d, 40.0).map(|(t, m)| shade(o + d * t, d, m, t));
    let mut out = vec![];
    for k in 0..32 {
        let dir = k as f64 / 32.0 * std::f64::consts::TAU;
        let one = |no: usize| {
            render(32, 32, ss, Only::Boat(Boat { no, x: 0.0, z: 0.0, dir, bank: 0.0 }), |x, y| {
                let (o, d) = above((x - 16.0) / 6.6, (16.0 - y) / 6.6 + 0.22);
                hit(o, d).map_or([0.0; 4], |c| [(c.0 + c.1 + c.2) / 3.0, 0.0, 0.0, 1.0])
            })
        };
        for (a, b) in one(6).iter().zip(one(7).iter()) {
            // 濃さは、縁の画素で物に当たった光線の割合。明るさは、当たった分の平均
            let n = a[3].max(1e-9);
            let (p, q) = (tone(a[0] / n, 0.8), tone(b[0] / n, 0.8));
            out.extend([byte(p), byte(q - p), byte(a[3])]);
        }
    }
    let mark = render(28, 32, ss, Only::Mark, |x, y| {
        let (o, d) = above((x - 14.0) / 11.0, (26.0 - y) / 11.0);
        hit(o + MARK, d).map_or([0.0; 4], |c| [c.0, c.1, c.2, 1.0])
    });
    for c in mark {
        let n = c[3].max(1e-9);
        out.extend([byte(tone(c[0] / n, 0.8)), byte(tone(c[1] / n, 0.8)), byte(tone(c[2] / n, 0.8)), byte(c[3])]);
    }
    out
}

/// 真横から見た、右へ走る艇。水面から上だけ。112×44 画素の大(1m が 30 画素)、86×35 画素の中(23 画素)、64×26 画素の小(17 画素)。
/// 1 画素は、draw_pieces の艇と同じ 3 バイト。
fn draw_side(ss: usize) -> Vec<u8> {
    let byte = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut out = vec![];
    for (w, h, scale) in [(112, 44, 30.0), (86, 35, 23.0), (64, 26, 17.0)] {
        let one = |no: usize| {
            render(w, h, ss, Only::Boat(Boat { no, x: 0.0, z: 0.0, dir: 0.0, bank: 0.0 }), |x, y| {
                // 少し上から見下ろす、平行な光線
                let (s, c) = 11f64.to_radians().sin_cos();
                let d = V(0.0, -s, c);
                let (sx, sy) = ((x - w as f64 / 2.0) / scale, (h as f64 - 5.0 - y) / scale);
                let o = V(sx, c * sy, s * sy) - d * 12.0;
                match march(o, d, 40.0) {
                    Some((t, m)) if (o + d * t).1 > -0.02 => {
                        let c = shade(o + d * t, d, m, t);
                        [(c.0 + c.1 + c.2) / 3.0, 0.0, 0.0, 1.0]
                    }
                    _ => [0.0; 4],
                }
            })
        };
        for (a, b) in one(6).iter().zip(one(7).iter()) {
            let n = a[3].max(1e-9);
            let (p, q) = (tone(a[0] / n, 0.8), tone(b[0] / n, 0.8));
            out.extend([byte(p), byte(q - p), byte(a[3])]);
        }
    }
    out
}

fn main() {
    let arg: Vec<String> = std::env::args().collect();
    let ss: usize = arg.get(2).and_then(|a| a.parse().ok()).unwrap_or(4);
    let out = match arg.get(1).map(|s| s.as_str()) {
        Some("menu") => draw_menu(ss),
        Some("water") => draw_water(ss),
        Some("pieces") => draw_pieces(ss),
        Some("title") => draw_title(ss),
        Some("side") => draw_side(ss),
        _ => {
            eprintln!("使い方: cg menu|water|pieces|title|side [光線の数の平方根]");
            std::process::exit(2);
        }
    };
    std::io::stdout().write_all(&out).unwrap();
}
