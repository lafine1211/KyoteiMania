//! ミニゲームのモーターの唸り。録音は使わず、波形を計算して、音の再生プログラムへ少しずつ流す。
//! レバーと艇の速さから決めた回転の高さが、0.1 秒ほどで音に出るように、ためる量を小さくする。
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

pub const RATE: u32 = 22050;
/// 1 回に作る長さ(標本の数。約 10 ミリ秒)。
const CHUNK: usize = 220;
/// 回転の高さ 1.0 のときの、爆発の回数(毎秒)。2 気筒 2 サイクルの 6,600 回転ほど。
const FIRE_HZ: f32 = 220.0;

/// 波形を作る。
struct Synth {
    phase: f32, // 2 回の爆発(左右の気筒)で 1 周
    rev: f32,
    gain: f32,
    noise: u32,
    low: f32,
}

impl Synth {
    fn new() -> Synth {
        Synth { phase: 0.0, rev: 0.25, gain: 0.0, noise: 0x1234_5678, low: 0.0 }
    }
    /// 回転の高さ `rev`(0〜1.1)と音の大きさ `gain`(0〜1)へ近づけながら、1 回分を作る。
    fn chunk(&mut self, rev: f32, gain: f32, out: &mut Vec<u8>) {
        out.clear();
        for _ in 0..CHUNK {
            // 回転は、握ると 0.2 秒ほどで追いつく
            self.rev += (rev - self.rev) * 0.0003;
            self.gain += (gain - self.gain) * 0.0008;
            self.noise ^= self.noise << 13;
            self.noise ^= self.noise >> 17;
            self.noise ^= self.noise << 5;
            let n = self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
            // 爆発の間隔に少しむらを付ける(低い回転ほど大きい)
            self.phase += FIRE_HZ * self.rev / 2.0 / RATE as f32 * (1.0 + n * 0.25 * (1.1 - self.rev).max(0.0));
            self.phase -= self.phase.floor();
            let x = self.phase * std::f32::consts::TAU;
            // 倍音を重ねる。小さいスピーカーは低い音が出ないので、高い倍音を多めにする
            let mut s = 0.22 * x.sin();
            for k in 1..=9 {
                let k = k as f32;
                s += (x * 2.0 * k + k * k * 0.35).sin() / k.powf(0.65) * 0.36;
            }
            // 排気の音: 爆発のたびに強くなる雑音
            self.low += (n - self.low) * 0.35;
            let burst = (0.5 + 0.5 * (x * 2.0).cos()).powi(3);
            s += self.low * (0.25 + 0.9 * burst) * (0.35 + 0.5 * self.rev);
            let v = (s * (0.75 + 0.45 * self.rev)).tanh() * self.gain;
            out.extend_from_slice(&((v * 22000.0) as i16).to_le_bytes());
        }
    }
}

#[derive(Default)]
struct Shared {
    rev: AtomicU32,
    gain: AtomicU32,
    stop: AtomicBool,
}

/// 鳴らしている唸り。`update` を画面の繰り返しごとに呼ぶ。
#[derive(Default)]
pub struct Engine {
    live: Option<Arc<Shared>>,
}

impl Engine {
    /// 鳴らすなら(回転の高さ、音の大きさ)、止めるなら None。止めるときは、回転を落としながら消える。
    pub fn update(&mut self, want: Option<(f32, f32)>) {
        match want {
            Some((rev, gain)) => {
                let fresh = self.live.is_none();
                let sh = self.live.get_or_insert_with(Default::default);
                sh.rev.store(rev.to_bits(), Ordering::Relaxed);
                sh.gain.store(gain.to_bits(), Ordering::Relaxed);
                if fresh {
                    let sh = sh.clone();
                    std::thread::spawn(move || run(sh));
                }
            }
            None => {
                if let Some(sh) = self.live.take() {
                    sh.stop.store(true, Ordering::Relaxed);
                }
            }
        }
    }
}

/// 標準入力から波形を受け取る再生プログラムを起こす。PipeWire がなければ aplay。
fn player() -> Option<Child> {
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() }));
    let rate = RATE.to_string();
    let spawn = |cmd: &str, args: &[&str]| {
        Command::new(cmd).args(args).env("XDG_RUNTIME_DIR", &runtime).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
    };
    spawn("pw-cat", &["-p", "--raw", "--latency", "30ms", "--rate", &rate, "--channels", "1", "--format", "s16", "-"])
        .or_else(|| spawn("aplay", &["-q", "-t", "raw", "-f", "S16_LE", "-r", &rate, "-c", "1", "--buffer-time", "60000", "-"]))
}

/// 再生プログラムと、波形を流し込む管。
pub fn open_player() -> Option<(Child, std::process::ChildStdin)> {
    let mut child = player()?;
    let pipe = child.stdin.take()?;
    // 管にたまる量を小さくする(初めの大きさのままでは、1 秒以上遅れて聞こえる)
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::fd::AsRawFd;
        libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 4096);
    }
    Some((child, pipe))
}

fn run(sh: Arc<Shared>) {
    let Some((mut child, mut pipe)) = open_player() else { return };
    let (mut syn, mut buf) = (Synth::new(), Vec::with_capacity(CHUNK * 2));
    let mut tail = 0;
    // 止めるときは、約 0.7 秒かけて消す
    while tail < 70 {
        let get = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Relaxed));
        let (mut rev, mut gain) = (get(&sh.rev), get(&sh.gain));
        if sh.stop.load(Ordering::Relaxed) {
            tail += 1;
            rev *= 0.6;
            gain *= if tail < 30 { 0.6 } else { 0.0 };
        }
        syn.chunk(rev, gain, &mut buf);
        if pipe.write_all(&buf).is_err() {
            break;
        }
    }
    drop(pipe); // 閉じると、再生プログラムが終わる
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(rev: f32, gain: f32) -> Vec<f32> {
        let (mut s, mut b, mut v) = (Synth::new(), vec![], vec![]);
        for _ in 0..200 {
            s.chunk(rev, gain, &mut b);
            v.extend(b.chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0));
        }
        v.split_off(v.len() - 8192)
    }
    /// 波の繰り返しの長さから、爆発の回数(毎秒)を測る。
    fn pitch(v: &[f32]) -> f32 {
        let c: Vec<f32> = (60..500).map(|l| v.iter().zip(&v[l..]).take(6000).map(|(x, y)| x * y).sum()).collect();
        let top = c.iter().cloned().fold(0.0, f32::max);
        // 2 周期・3 周期の所も同じくらい高いので、初めの山を取る
        let i = (1..c.len() - 1).find(|&i| c[i] > 0.85 * top && c[i] >= c[i - 1] && c[i] >= c[i + 1]);
        let lag = i.map(|i| i + 60);
        2.0 * RATE as f32 / lag.unwrap() as f32
    }

    #[test]
    fn the_pitch_follows_the_revs_and_mute_is_silent() {
        let v = render(1.0, 1.0);
        let p = pitch(&v);
        assert!((p - FIRE_HZ).abs() < 12.0, "{p}");
        let q = pitch(&render(0.6, 1.0));
        assert!((q - FIRE_HZ * 0.6).abs() < 12.0, "{q}");
        assert!(v.iter().all(|x| x.abs() < 0.7) && v.iter().any(|x| x.abs() > 0.3));
        assert!(render(1.0, 0.0).iter().all(|x| x.abs() < 1e-3));
    }

    /// 1 走分の唸りを WAV にする(通常は実行しない)。KYOTEI_PREVIEW_DIR が要る。
    #[test]
    #[ignore]
    fn preview_engine_wav() {
        let (mut s, mut b, mut pcm) = (Synth::new(), vec![], vec![]);
        for i in 0..1100 {
            let t = i as f32 / 100.0;
            // 待機 2 秒 → 全速 5 秒 → 0.6 秒放す → 全速 → 通過して消える
            let v = if t < 2.0 { 0.0 } else { 1.0 - (-(t - 2.0) / 3.1).exp() };
            let (rev, g) = if t < 2.0 { (0.28, 0.45) } else if (7.0..7.6).contains(&t) { (0.5, 0.5) } else if t < 9.5 { (0.62 + 0.38 * v, 0.9) } else { (0.5, 0.0) };
            s.chunk(rev, g, &mut b);
            pcm.extend_from_slice(&b);
        }
        let mut w = crate::ui::tone_wav(&[], 0.0);
        w[4..8].copy_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
        w[40..44].copy_from_slice(&(pcm.len() as u32).to_le_bytes());
        w.extend(pcm);
        std::fs::write(format!("{}/engine.wav", std::env::var("KYOTEI_PREVIEW_DIR").unwrap()), w).unwrap();
    }
}
