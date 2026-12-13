//! マクロの名前の入力。英数字と、ローマ字かな漢字変換(cp0-ime と同じ部品)。
use crate::anthy::{AnthyEngine, Segment};
use crate::romaji::{KanaMode, RomajiBuffer};

/// 名前の長さの上限(文字数)。
pub const MAX: usize = 24;

pub enum Key {
    Char(char),
    Space,
    Enter,
    Back,
    Esc,
    Tab,
    Left,
    Right,
    Up,
    Down,
    /// 変換中: 今の文節を短く・長くする
    Shrink,
    Grow,
}

pub enum Done {
    Continue,
    Accept(String),
    Cancel,
}

struct Conv {
    kana: String,
    segs: Vec<Segment>,
    cur: usize,
}

pub struct NameInput {
    pub text: String,
    pub kana_on: bool,
    rb: RomajiBuffer,
    conv: Option<Conv>,
}

impl NameInput {
    /// 英数字だけの名前は英数字で、それ以外(空を含む)はかなで始める。
    pub fn new(text: &str) -> Self {
        let kana_on = text.is_empty() || !text.is_ascii();
        NameInput { text: text.to_string(), kana_on, rb: RomajiBuffer::new(), conv: None }
    }

    pub fn converting(&self) -> bool {
        self.conv.is_some()
    }

    fn len(&self) -> usize {
        let c = self.conv.as_ref().map(|c| c.kana.chars().count()).unwrap_or(0);
        self.text.chars().count() + self.rb.display().chars().count() + c
    }

    /// 打ち込み中の部分: (変換前のかな, 変換中の文節の並びと今の文節)。
    pub fn preedit(&self) -> (String, Vec<String>, usize) {
        match &self.conv {
            Some(c) => (String::new(), c.segs.iter().map(|s| s.current().to_string()).collect(), c.cur),
            None => (self.rb.display(), vec![], 0),
        }
    }

    /// 変換中の今の文節の候補の番号と数。
    pub fn candidate(&self) -> Option<(usize, usize)> {
        let c = self.conv.as_ref()?;
        let s = c.segs.get(c.cur)?;
        Some((s.selected + 1, s.candidates.len()))
    }

    fn commit(&mut self, engine: &mut Option<AnthyEngine>) {
        if let Some(c) = self.conv.take() {
            for s in &c.segs {
                self.text.push_str(s.current());
            }
            if let Some(e) = engine.as_mut() {
                e.commit(&c.segs);
            }
            self.text = self.text.chars().take(MAX).collect();
        }
    }

    fn cancel_conv(&mut self) {
        if let Some(c) = self.conv.take() {
            self.rb.clear();
            self.rb.kana = c.kana;
        }
    }

    /// キーを 1 つ受ける。engine は初めて変換するときに作る(無い端末ではかなのまま)。
    pub fn key(&mut self, k: Key, engine: &mut Option<AnthyEngine>) -> Done {
        if let Some(c) = self.conv.as_mut() {
            match k {
                Key::Space | Key::Down => {
                    if let Some(s) = c.segs.get_mut(c.cur) {
                        s.selected = (s.selected + 1) % s.candidates.len().max(1);
                    }
                }
                Key::Up => {
                    if let Some(s) = c.segs.get_mut(c.cur) {
                        let n = s.candidates.len().max(1);
                        s.selected = (s.selected + n - 1) % n;
                    }
                }
                Key::Left => c.cur = c.cur.saturating_sub(1),
                Key::Right => c.cur = (c.cur + 1).min(c.segs.len().saturating_sub(1)),
                Key::Shrink | Key::Grow => {
                    let d = if matches!(k, Key::Shrink) { -1 } else { 1 };
                    if let Some(e) = engine.as_mut() {
                        let segs = e.resize_segment(c.cur, d);
                        if !segs.is_empty() {
                            c.segs = segs;
                            c.cur = c.cur.min(c.segs.len() - 1);
                        }
                    }
                }
                Key::Enter => self.commit(engine),
                Key::Back | Key::Esc => self.cancel_conv(),
                Key::Char(_) | Key::Tab => {
                    self.commit(engine);
                    return self.key(k, engine);
                }
            }
            return Done::Continue;
        }
        match k {
            Key::Esc => return Done::Cancel,
            Key::Tab => {
                let s = self.rb.flush(KanaMode::Hiragana);
                self.text.push_str(&s);
                self.kana_on = !self.kana_on;
            }
            Key::Char(ch) => {
                if self.len() < MAX {
                    if self.kana_on {
                        self.rb.push(ch, KanaMode::Hiragana);
                    } else {
                        self.text.push(ch);
                    }
                }
            }
            Key::Space => {
                if self.rb.is_empty() {
                    if self.len() < MAX {
                        self.text.push(' ');
                    }
                } else {
                    let kana = self.rb.flush(KanaMode::Hiragana);
                    let e = engine.get_or_insert_with(AnthyEngine::new);
                    let segs = e.convert(&kana);
                    self.conv = Some(Conv { kana, segs, cur: 0 });
                }
            }
            Key::Enter => {
                if self.rb.is_empty() {
                    return Done::Accept(self.text.trim().to_string());
                }
                let s = self.rb.flush(KanaMode::Hiragana);
                self.text.push_str(&s);
            }
            Key::Back => {
                if !self.rb.backspace() {
                    self.text.pop();
                }
            }
            _ => {}
        }
        Done::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typ(n: &mut NameInput, e: &mut Option<AnthyEngine>, s: &str) {
        for c in s.chars() {
            n.key(Key::Char(c), e);
        }
    }

    #[test]
    fn typing_kana_ascii_converting_and_cancelling() {
        // libanthy の無い所(Mac の試験)では、変換してもかなのまま
        let mut e = None;
        let mut n = NameInput::new("");
        assert!(n.kana_on);
        typ(&mut n, &mut e, "honmei");
        assert_eq!(n.preedit().0, "ほんめい");
        n.key(Key::Space, &mut e);
        assert!(n.converting());
        n.key(Key::Back, &mut e); // 変換をやめると、かなに戻る
        assert!(!n.converting());
        assert_eq!(n.preedit().0, "ほんめい");
        n.key(Key::Enter, &mut e); // かなのまま確定
        assert_eq!(n.text, "ほんめい");
        n.key(Key::Tab, &mut e); // 英数字へ
        typ(&mut n, &mut e, "a1");
        assert!(matches!(n.key(Key::Enter, &mut e), Done::Accept(s) if s == "ほんめいa1"));
    }

    #[test]
    fn ascii_names_start_in_ascii_and_length_is_capped() {
        let mut e = None;
        let mut n = NameInput::new("In1A1");
        assert!(!n.kana_on);
        n.key(Key::Back, &mut e);
        typ(&mut n, &mut e, &"x".repeat(40));
        assert_eq!(n.text.chars().count(), MAX);
        assert!(matches!(NameInput::new("x").key(Key::Esc, &mut e), Done::Cancel));
        // 変換中に次の文字を打つと、確定してから続ける
        let mut n = NameInput::new("");
        typ(&mut n, &mut e, "ka");
        n.key(Key::Space, &mut e);
        typ(&mut n, &mut e, "ki");
        n.key(Key::Enter, &mut e);
        assert_eq!(n.text, "かき");
    }
}
