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
    /// 文字を入れる位置(`text` の先頭から数えた文字数。0 は先頭、文字数は末尾)。
    cursor: usize,
    pub kana_on: bool,
    rb: RomajiBuffer,
    conv: Option<Conv>,
}

impl NameInput {
    /// 英数字だけの名前は英数字で、それ以外(空を含む)はかなで始める。
    pub fn new(text: &str) -> Self {
        let kana_on = text.is_empty() || !text.is_ascii();
        NameInput { text: text.to_string(), cursor: text.chars().count(), kana_on, rb: RomajiBuffer::new(), conv: None }
    }

    /// カーソルの前と後ろの確定した文字(打っているかなは、この間に入る)。
    pub fn before_after(&self) -> (String, String) {
        (self.text.chars().take(self.cursor).collect(), self.text.chars().skip(self.cursor).collect())
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map(|(i, _)| i).unwrap_or(self.text.len())
    }

    /// カーソルの位置に文字を入れて、カーソルを入れた文字の後ろへ。
    fn insert(&mut self, s: &str) {
        let at = self.byte_at(self.cursor);
        self.text.insert_str(at, s);
        self.cursor += s.chars().count();
    }

    /// カーソルの前の 1 文字を消す。
    fn delete_before(&mut self) {
        if self.cursor > 0 {
            let (a, b) = (self.byte_at(self.cursor - 1), self.byte_at(self.cursor));
            self.text.replace_range(a..b, "");
            self.cursor -= 1;
        }
    }

    /// 打っているかなを確定して、文字にする。
    fn flush_kana(&mut self) {
        let s = self.rb.flush(KanaMode::Hiragana);
        self.insert(&s);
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
                self.insert(s.current());
            }
            if let Some(e) = engine.as_mut() {
                e.commit(&c.segs);
            }
            self.text = self.text.chars().take(MAX).collect();
            self.cursor = self.cursor.min(self.text.chars().count());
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
                self.flush_kana();
                self.kana_on = !self.kana_on;
            }
            // カーソルを動かす。打っているかなは、先に確定する
            Key::Left => {
                self.flush_kana();
                self.cursor = self.cursor.saturating_sub(1);
            }
            Key::Right => {
                self.flush_kana();
                self.cursor = (self.cursor + 1).min(self.text.chars().count());
            }
            Key::Char(ch) => {
                if self.len() < MAX {
                    if self.kana_on {
                        self.rb.push(ch, KanaMode::Hiragana);
                    } else {
                        self.insert(&ch.to_string());
                    }
                }
            }
            Key::Space => {
                if self.rb.is_empty() {
                    if self.len() < MAX {
                        self.insert(" ");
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
                self.flush_kana();
            }
            Key::Back if !self.rb.backspace() => {
                self.delete_before();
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
    fn the_cursor_moves_and_edits_in_the_middle() {
        let mut e = None;
        let mut n = NameInput::new("abcd");
        n.key(Key::Left, &mut e);
        n.key(Key::Left, &mut e);
        typ(&mut n, &mut e, "X");
        assert_eq!(n.before_after(), ("abX".to_string(), "cd".to_string()));
        n.key(Key::Back, &mut e);
        assert_eq!((n.text.as_str(), n.before_after().0.as_str()), ("abcd", "ab"));
        n.key(Key::Right, &mut e);
        typ(&mut n, &mut e, "Y");
        assert_eq!(n.text, "abcYd");
        // 端を越えて動かない
        for _ in 0..10 {
            n.key(Key::Right, &mut e);
        }
        assert_eq!(n.before_after().1, "");
        for _ in 0..10 {
            n.key(Key::Left, &mut e);
        }
        assert_eq!(n.before_after().0, "");
        n.key(Key::Back, &mut e);
        assert_eq!(n.text, "abcYd", "先頭では消すものがない");
        // かなを打っている途中で動かすと、かなを確定してから動く
        let mut n = NameInput::new("");
        typ(&mut n, &mut e, "ka");
        n.key(Key::Left, &mut e);
        assert_eq!(n.text, "か");
        assert_eq!(n.before_after(), (String::new(), "か".to_string()));
        typ(&mut n, &mut e, "ki");
        assert_eq!(n.preedit().0, "き");
        n.key(Key::Enter, &mut e);
        assert_eq!(n.text, "きか", "カーソルの位置に入る");
        // 日本語と英数字の切り替え(Ctrl+J は Tab と同じ)
        assert!(n.kana_on);
        n.key(Key::Tab, &mut e);
        assert!(!n.kana_on);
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
