//! 起動の画面の短い曲。録音は使わず、波形を計算して鳴らす。
//! 1 拍 0.4 秒。6 拍で駆け上がり、題に光が走る所(2.4 秒)で最後の和音を鳴らす。
use crate::engine;
use std::f32::consts::TAU;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const RATE: f32 = engine::RATE as f32;
/// 8 分音符の秒。
const STEP: f32 = 0.2;
/// 曲の長さ(秒)。
const LEN: f32 = 4.4;

/// 音の高さ(MIDI の番号。69 が 440 Hz)。
fn hz(n: i32) -> f32 {
    440.0 * 2f32.powf((n - 69) as f32 / 12.0)
}

/// のこぎり波に近い音を足す。`bright` は倍音の数。
fn tone(buf: &mut [f32], at: f32, dur: f32, note: i32, amp: f32, bright: i32) {
    let f = hz(note);
    let from = (at * RATE) as usize;
    let n = (dur * RATE) as usize;
    for i in 0..n {
        let Some(out) = buf.get_mut(from + i) else { break };
        let t = i as f32 / RATE;
        let env = (t / 0.006).min(1.0) * (-2.2 * t / dur).exp() * ((dur - t) / 0.02).clamp(0.0, 1.0);
        let mut s = 0.0;
        for k in 1..=bright {
            let k = k as f32;
            if f * k > RATE * 0.42 {
                break;
            }
            // わずかにずらした 2 つを重ねて、厚みを出す
            s += ((TAU * f * k * 1.003 * t).sin() + (TAU * f * k * 0.997 * t + 0.7 * k).sin()) / k * 0.5;
        }
        *out += s * env * amp;
    }
}

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// 雑音を足す(小太鼓、シンバル)。`dull` が大きいほど、こもった音。
fn hiss(buf: &mut [f32], nz: &mut Noise, at: f32, decay: f32, amp: f32, dull: f32) {
    let from = (at * RATE) as usize;
    let mut low = 0.0;
    for i in 0..(decay * 6.0 * RATE) as usize {
        let Some(out) = buf.get_mut(from + i) else { break };
        let n = nz.next();
        low += (n - low) * dull;
        *out += (n - low) * (-(i as f32) / RATE / decay).exp() * amp;
    }
}

fn kick(buf: &mut [f32], at: f32, amp: f32) {
    let from = (at * RATE) as usize;
    let mut phase = 0.0;
    for i in 0..(0.22 * RATE) as usize {
        let Some(out) = buf.get_mut(from + i) else { break };
        let t = i as f32 / RATE;
        phase += (65.0 + 190.0 * (-t * 32.0).exp()) / RATE;
        *out += (TAU * phase).sin() * (-t * 15.0).exp() * amp;
    }
}

/// 曲の波形(-1〜1)。
fn song() -> Vec<f32> {
    let mut b = vec![0.0f32; (LEN * RATE) as usize];
    let mut nz = Noise(0x2545_f491);
    // 8 分音符ごとの和音(根音と、上の 2 音)と旋律。イ短調から、イ長調の和音で終わる
    const AM: [i32; 3] = [57, 60, 64];
    const F: [i32; 3] = [53, 57, 60];
    const G: [i32; 3] = [55, 59, 62];
    let chords = [AM, AM, AM, AM, F, F, G, G, F, F, G, G];
    let lead = [69, 72, 76, 81, 81, 84, 83, 79, 77, 81, 79, 83];
    for (i, (c, &m)) in chords.iter().zip(&lead).enumerate() {
        let at = i as f32 * STEP;
        tone(&mut b, at, STEP * 1.25, m, 0.34, 10);
        tone(&mut b, at, STEP * 0.9, c[0] - 12, 0.30, 8);
        // 16 分音符の分散和音
        for k in 0..2 {
            tone(&mut b, at + k as f32 * STEP / 2.0, STEP * 0.5, c[(i * 2 + k) % 3] + 12, 0.13, 6);
            hiss(&mut b, &mut nz, at + k as f32 * STEP / 2.0, 0.012, 0.10, 0.7);
        }
        if i % 2 == 0 {
            kick(&mut b, at, 0.55);
        }
        if i % 4 == 2 {
            hiss(&mut b, &mut nz, at, 0.05, 0.34, 0.25);
        }
    }
    // 最後の 1 拍は、小太鼓を細かく打って盛り上げる
    for k in 0..4 {
        hiss(&mut b, &mut nz, (10.0 + k as f32 * 0.5) * STEP, 0.035, 0.16 + 0.06 * k as f32, 0.25);
    }
    // 終わりの和音
    let end = 12.0 * STEP;
    for (n, a) in [(45, 0.30), (57, 0.22), (69, 0.22), (73, 0.22), (76, 0.22), (85, 0.30)] {
        tone(&mut b, end, LEN - end, n, a, 9);
    }
    kick(&mut b, end, 0.7);
    hiss(&mut b, &mut nz, end, 0.32, 0.26, 0.5);
    // 艇が通り過ぎる水の音: 近づくと大きく、離れると小さい
    let mut low = 0.0;
    for (i, v) in b.iter_mut().enumerate() {
        let t = i as f32 / RATE;
        low += (nz.next() - low) * 0.22;
        *v += low * 0.55 * (-((t - 1.0) / 0.55).powi(2)).exp();
    }
    // 残響
    let d = (0.17 * RATE) as usize;
    for i in d..b.len() {
        b[i] += b[i - d] * 0.24;
    }
    let peak = b.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let n = b.len() as f32;
    for (i, v) in b.iter_mut().enumerate() {
        *v = *v / peak * ((n - i as f32) / (0.5 * RATE)).min(1.0);
    }
    b
}

/// 鳴らしている曲。
pub struct Bgm(Arc<State>);

#[derive(Default)]
struct State {
    stop: AtomicBool,
    /// 音が流れ始めた。
    flowing: AtomicBool,
}

impl Bgm {
    pub fn start(volume: f32) -> Bgm {
        let st = Arc::new(State::default());
        let s = st.clone();
        std::thread::spawn(move || {
            run(&s, volume);
            s.flowing.store(true, Ordering::Relaxed); // 鳴らせなかったときも、待たせない
        });
        Bgm(st)
    }
    /// 0.15 秒ほどで消す。
    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
    pub fn flowing(&self) -> bool {
        self.0.flowing.load(Ordering::Relaxed)
    }
}

fn run(st: &State, volume: f32) {
    // 再生プログラムは起きるのに時間がかかるので、波形を作る前に起こす
    let Some((mut child, mut pipe)) = engine::open_player() else { return };
    let song = song();
    let (mut gain, mut buf) = (1.0f32, vec![]);
    for (i, part) in song.chunks(220).enumerate() {
        buf.clear();
        for v in part {
            if st.stop.load(Ordering::Relaxed) {
                gain = (gain - 1.0 / (0.15 * RATE)).max(0.0);
            }
            buf.extend_from_slice(&((v * gain * volume * 20000.0) as i16).to_le_bytes());
        }
        if pipe.write_all(&buf).is_err() || gain <= 0.0 {
            break;
        }
        // 管(4,096 バイト)に入りきらない量を書けたら、再生プログラムが読み始めている
        if (i + 1) * 440 > 4096 + 880 {
            st.flowing.store(true, Ordering::Relaxed);
        }
    }
    drop(pipe);
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `from` 秒から 0.15 秒の、高さ `f` の成分の強さ。
    fn power(s: &[f32], from: f32, f: f32) -> f32 {
        let a = (from * RATE) as usize;
        let (mut x, mut y) = (0.0, 0.0);
        for (i, v) in s[a..a + (0.15 * RATE) as usize].iter().enumerate() {
            let p = TAU * f * i as f32 / RATE;
            x += v * p.cos();
            y += v * p.sin();
        }
        x.hypot(y)
    }

    #[test]
    fn the_song_rises_to_the_last_chord_and_fades_out() {
        let s = song();
        assert!(s.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        assert!(s[s.len() - 200..].iter().all(|v| v.abs() < 0.01), "終わりは無音");
        // 旋律の初めはラ(440 Hz)、終わりの和音は長調(ド♯があり、ドはない)
        assert!(power(&s, 0.02, hz(69)) > 3.0 * power(&s, 0.02, hz(70)));
        assert!(power(&s, 2.6, hz(73)) > 3.0 * power(&s, 2.6, hz(72)));
    }

    #[test]
    #[ignore = "writes a WAV: set KYOTEI_PREVIEW_DIR"]
    fn write_wav() {
        let dir = std::path::PathBuf::from(std::env::var("KYOTEI_PREVIEW_DIR").unwrap());
        let pcm: Vec<i16> = song().iter().map(|v| (v * 20000.0) as i16).collect();
        std::fs::write(dir.join("title.wav"), crate::ui::wav(&pcm)).unwrap();
    }
}
