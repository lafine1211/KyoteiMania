//! マクロ: 利用者が端末の画面で組む条件と、条件に合ったレースへの動き。SD に名前を付けて保存し、読み込む。
//!
//! 条件は「項目・比べ方・値」の組で、すべてを満たすレースが当てはまる(AND)。項目は前日に分かる情報だけ
//! (番組表、予想、節のグレード)。動きは、一覧の絞り込み、締切の通知の自動登録、一覧の印、成績の集計。
use crate::data::Race;
use crate::model::Prediction;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 艇ごとの項目の、何号艇か(0..6)。
pub type Lane = u8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    Star,
    Yellow,
    Venue,
    RaceNo,
    Hour,
    Grade,
    Class,
    Day,
    PLine,
    PBox,
    TopWin,
    TopBoat,
    InFour,
    BoatGrade(Lane),
    NatWin(Lane),
    LocalWin(Lane),
    Motor2(Lane),
    Boat2(Lane),
    Age(Lane),
    Weight(Lane),
    WinProb(Lane),
}

/// 項目の順(画面で Z・C で切り替える順)。艇ごとの項目は 1〜6 号艇の分を並べる。
pub fn all_fields() -> Vec<Field> {
    let mut v = vec![
        Field::Star, Field::Yellow, Field::Venue, Field::RaceNo, Field::Hour, Field::Grade, Field::Class, Field::Day,
        Field::PLine, Field::PBox, Field::TopWin, Field::TopBoat, Field::InFour,
    ];
    for l in 0..6 {
        v.extend([
            Field::BoatGrade(l), Field::NatWin(l), Field::LocalWin(l), Field::Motor2(l), Field::Boat2(l), Field::Age(l),
            Field::Weight(l), Field::WinProb(l),
        ]);
    }
    v
}

pub const GRADES: [&str; 8] = ["SG", "G1", "G2", "G3", "女子戦", "ルーキー", "マスターズ", "一般"];
pub const CLASSES: [&str; 5] = ["優勝", "準優", "特選", "予選", "一般"];
pub const BOAT_GRADES: [&str; 4] = ["A1", "A2", "B1", "B2"];

/// 値の種類と、取りうる範囲。
enum Kind {
    /// 選ぶ値(番号で持つ): 名前の一覧。
    Choice(&'static [&'static str]),
    /// はい・いいえ。
    Bool,
    /// 数: 下限、上限、刻み。
    Num(f64, f64, f64),
}

fn kind(f: Field) -> Kind {
    use Field::*;
    match f {
        Star => Kind::Num(1.0, 5.0, 1.0),
        Yellow => Kind::Bool,
        Venue => Kind::Choice(&crate::data::VENUES),
        RaceNo => Kind::Num(1.0, 12.0, 1.0),
        Hour => Kind::Num(8.0, 21.0, 1.0),
        Grade => Kind::Choice(&GRADES),
        Class => Kind::Choice(&CLASSES),
        Day => Kind::Num(1.0, 7.0, 1.0),
        PLine | PBox | TopWin | WinProb(_) => Kind::Num(0.0, 100.0, 5.0),
        TopBoat | InFour => Kind::Num(1.0, 6.0, 1.0),
        BoatGrade(_) => Kind::Choice(&BOAT_GRADES),
        NatWin(_) | LocalWin(_) => Kind::Num(0.0, 10.0, 0.5),
        Motor2(_) | Boat2(_) => Kind::Num(0.0, 100.0, 5.0),
        Age(_) => Kind::Num(15.0, 70.0, 1.0),
        Weight(_) => Kind::Num(40.0, 70.0, 1.0),
    }
}

/// 項目の名前(画面に出す)。
pub fn field_name(f: Field) -> String {
    use Field::*;
    let lane = |l: Lane| format!("{}号艇の", l + 1);
    match f {
        Star => "★の数".into(),
        Yellow => "黄色の★".into(),
        Venue => "会場".into(),
        RaceNo => "レース番号".into(),
        Hour => "締切の時".into(),
        Grade => "節のグレード".into(),
        Class => "レースの種類".into(),
        Day => "節の日目".into(),
        PLine => "本線の確率(%)".into(),
        PBox => "ボックスの確率(%)".into(),
        TopWin => "本命の1着確率(%)".into(),
        TopBoat => "本命の艇番".into(),
        InFour => "4艇に入る艇番".into(),
        BoatGrade(l) => format!("{}級", lane(l)),
        NatWin(l) => format!("{}全国勝率", lane(l)),
        LocalWin(l) => format!("{}当地勝率", lane(l)),
        Motor2(l) => format!("{}モーター2連率", lane(l)),
        Boat2(l) => format!("{}ボート2連率", lane(l)),
        Age(l) => format!("{}年齢", lane(l)),
        Weight(l) => format!("{}体重", lane(l)),
        WinProb(l) => format!("{}1着確率(%)", lane(l)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Eq,
    Ne,
    Ge,
    Le,
}

impl Op {
    /// 値のあとに付ける言葉(「3 以上」「A1 以外」)。= は何も付けない。
    pub fn text(self) -> &'static str {
        match self {
            Op::Eq => "",
            Op::Ne => "以外",
            Op::Ge => "以上",
            Op::Le => "以下",
        }
    }
    /// 比べ方を選んでいるときに出す名前。
    pub fn name(self) -> &'static str {
        match self {
            Op::Eq => "と同じ",
            Op::Ne => "以外",
            Op::Ge => "以上",
            Op::Le => "以下",
        }
    }
}

/// その項目で使える比べ方。選ぶ値とはい・いいえは = と ≠、数は ≥・≤・=。
pub fn ops(f: Field) -> &'static [Op] {
    match kind(f) {
        Kind::Num(..) => &[Op::Ge, Op::Le, Op::Eq],
        _ => &[Op::Eq, Op::Ne],
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cond {
    pub field: Field,
    pub op: Op,
    /// 数はその値、選ぶ値は一覧の番号、はい・いいえは 1 / 0。
    pub value: f64,
    /// 前の条件と「または」(OR)でつなぐ。false は「かつ」(AND)。1 つ目の条件では使わない。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub or: bool,
    /// 条件の前の「(」と、後ろの「)」の数(0〜3)。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub open: u8,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub close: u8,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// かっこが合っているか(途中で「)」が多くならず、最後に数がそろう)。
pub fn parens_ok(conds: &[Cond]) -> bool {
    let mut d: i32 = 0;
    for c in conds {
        d += c.open as i32 - c.close as i32;
        if d < 0 {
            return false;
        }
    }
    d == 0
}

enum Tok {
    Open,
    Close,
    And,
    Or,
    Val(bool),
}

/// かっこ → AND → OR の順に計算する。
fn eval(t: &[Tok], i: &mut usize) -> bool {
    let mut any = false;
    let mut group = true;
    loop {
        let v = match t.get(*i) {
            Some(Tok::Open) => {
                *i += 1;
                let v = eval(t, i);
                *i += 1; // 「)」
                v
            }
            Some(Tok::Val(v)) => {
                *i += 1;
                *v
            }
            _ => false,
        };
        group &= v;
        match t.get(*i) {
            Some(Tok::And) => *i += 1,
            Some(Tok::Or) => {
                *i += 1;
                any |= group;
                group = true;
            }
            _ => return any || group,
        }
    }
}

impl Cond {
    pub fn new(field: Field) -> Cond {
        let value = match kind(field) {
            Kind::Num(lo, hi, _) => match field {
                Field::Star => 4.0,
                Field::PLine | Field::PBox | Field::TopWin | Field::WinProb(_) => 50.0,
                Field::NatWin(_) | Field::LocalWin(_) => 6.0,
                Field::Motor2(_) | Field::Boat2(_) => 40.0,
                _ => lo.max(hi.min(lo)),
            },
            Kind::Bool => 1.0,
            Kind::Choice(_) => 0.0,
        };
        Cond { field, op: ops(field)[0], value, or: false, open: 0, close: 0 }
    }

    /// 値を 1 段動かす(dir は +1 / -1)。選ぶ値とはい・いいえは一回りする。
    pub fn step(&mut self, dir: i32) {
        match kind(self.field) {
            Kind::Num(lo, hi, s) => self.value = (self.value + s * dir as f64).clamp(lo, hi),
            Kind::Bool => self.value = if self.value > 0.5 { 0.0 } else { 1.0 },
            Kind::Choice(names) => {
                let n = names.len() as i32;
                self.value = ((self.value as i32 + dir).rem_euclid(n)) as f64;
            }
        }
    }

    /// 項目を変える(dir は +1 / -1)。比べ方と値は、その項目の既定に戻す。
    pub fn next_field(&mut self, dir: i32) {
        let all = all_fields();
        let i = all.iter().position(|f| *f == self.field).unwrap_or(0) as i32;
        let n = all.len() as i32;
        *self = Cond::new(all[(i + dir).rem_euclid(n) as usize]);
    }

    pub fn next_op(&mut self, dir: i32) {
        let o = ops(self.field);
        let i = o.iter().position(|x| *x == self.op).unwrap_or(0) as i32;
        self.op = o[(i + dir).rem_euclid(o.len() as i32) as usize];
    }

    pub fn value_text(&self) -> String {
        match kind(self.field) {
            Kind::Bool => if self.value > 0.5 { "はい" } else { "いいえ" }.into(),
            Kind::Choice(names) => names.get(self.value as usize).copied().unwrap_or("?").into(),
            Kind::Num(_, _, s) if s < 1.0 => format!("{:.1}", self.value),
            Kind::Num(..) => format!("{:.0}", self.value),
        }
    }

    #[allow(dead_code)] // tests and logs
    pub fn text(&self) -> String {
        format!("{} {}{}", field_name(self.field), self.value_text(), self.op.text())
    }
}

/// 条件に合ったときの動き。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Actions {
    /// Tab で切り替える一覧に、当てはまるレースだけの一覧を足す。
    pub list: bool,
    /// 当てはまるレースに、締切 5 分前と 3 分前の通知を自動で付ける。
    pub notify: bool,
    /// 一覧で、当てはまるレースに印を付ける。
    pub mark: bool,
    /// 結果のある日の成績を出し、結果がそろった日の成績を SD に残す。
    pub tally: bool,
}

impl Default for Actions {
    fn default() -> Self {
        Actions { list: true, notify: false, mark: true, tally: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Macro {
    pub name: String,
    pub conds: Vec<Cond>,
    #[serde(default)]
    pub actions: Actions,
}

impl Default for Macro {
    fn default() -> Self {
        Macro { name: String::new(), conds: vec![Cond::new(Field::Star)], actions: Actions::default() }
    }
}

/// 判定に使う、1 レースの値。
pub struct RaceView<'a> {
    pub race: &'a Race,
    pub pred: Option<&'a Prediction>,
    /// 節のグレード(表の値: SG、G1、G2、G3、Lady、Venus、Rookie、Takumi、Ippan)。
    pub grade: &'a str,
    pub perms: &'a [[usize; 3]],
}

fn grade_index(g: &str) -> usize {
    match g {
        "SG" => 0,
        "G1" => 1,
        "G2" => 2,
        "G3" => 3,
        "Lady" | "Venus" => 4,
        "Rookie" => 5,
        "Takumi" => 6,
        _ => 7,
    }
}

fn class_index(name: &str) -> usize {
    // 準優勝戦 holds 優勝 too: look for 準優 first
    for (k, v) in [("準優", 1), ("優勝", 0), ("ドリーム", 2), ("選抜", 2), ("特選", 2), ("特賞", 2), ("予選", 3)] {
        if name.contains(k) {
            return v;
        }
    }
    4
}

fn win_probs(p: &Prediction, perms: &[[usize; 3]]) -> [f64; 6] {
    let mut w = [0.0; 6];
    for (i, c) in perms.iter().enumerate() {
        w[c[0]] += p.p[i];
    }
    w
}

impl RaceView<'_> {
    /// 項目の値。分からないとき(予想がない、艇の情報がない)は None で、その条件は満たさない。
    fn value(&self, f: Field) -> Option<f64> {
        use Field::*;
        let boat = |l: Lane| self.race.boats.get(l as usize).and_then(|b| b.as_ref());
        let pct = |x: f64| (x * 1000.0).round() / 10.0;
        Some(match f {
            Star => self.pred?.star as f64,
            Yellow => self.pred?.b1 as u8 as f64,
            Venue => self.race.venue.checked_sub(1)? as f64,
            RaceNo => self.race.rno as f64,
            Hour => self.race.deadline.split_once(':')?.0.parse::<f64>().ok()?,
            Grade => grade_index(self.grade) as f64,
            Class => class_index(&self.race.name) as f64,
            Day => self.race.day as f64,
            PLine => pct(self.pred?.p_line),
            PBox => pct(self.pred?.p_box),
            TopWin => pct(win_probs(self.pred?, self.perms).iter().cloned().fold(0.0, f64::max)),
            TopBoat => {
                let w = win_probs(self.pred?, self.perms);
                (0..6).max_by(|a, b| w[*a].partial_cmp(&w[*b]).unwrap().then(b.cmp(a)))? as f64 + 1.0
            }
            InFour => return None, // matches() handles it (a set, not one value)
            BoatGrade(l) => {
                let g = boat(l)?.grade.clone();
                BOAT_GRADES.iter().position(|x| *x == g)? as f64
            }
            NatWin(l) => boat(l)?.nw,
            LocalWin(l) => boat(l)?.lw,
            Motor2(l) => boat(l)?.motor2,
            Boat2(l) => boat(l)?.boat2,
            Age(l) => boat(l)?.age,
            Weight(l) => boat(l)?.weight,
            WinProb(l) => pct(win_probs(self.pred?, self.perms)[l as usize]),
        })
    }

    pub fn matches_cond(&self, c: &Cond) -> bool {
        if c.field == Field::InFour {
            let Some(p) = self.pred else { return false };
            let has = p.four.contains(&((c.value as usize).saturating_sub(1)));
            return match c.op {
                Op::Ne => !has,
                _ => has,
            };
        }
        let Some(v) = self.value(c.field) else { return false };
        let eq = (v - c.value).abs() < 1e-9;
        match c.op {
            Op::Eq => eq,
            Op::Ne => !eq,
            Op::Ge => v >= c.value - 1e-9,
            Op::Le => v <= c.value + 1e-9,
        }
    }

    /// 条件を満たすか。かっこの中、AND、OR の順に計算する(「A AND B OR C」は「(A かつ B) または C」)。
    /// 条件が 1 つもないマクロは、何にも当てはまらない。
    /// かっこが合っていないマクロも、何にも当てはまらない。
    pub fn matches(&self, m: &Macro) -> bool {
        if m.conds.is_empty() || !parens_ok(&m.conds) {
            return false;
        }
        let mut t = vec![];
        for (i, c) in m.conds.iter().enumerate() {
            if i > 0 {
                t.push(if c.or { Tok::Or } else { Tok::And });
            }
            t.extend((0..c.open).map(|_| Tok::Open));
            t.push(Tok::Val(self.matches_cond(c)));
            t.extend((0..c.close).map(|_| Tok::Close));
        }
        eval(&t, &mut 0)
    }
}

// ---------- SD への保存 ----------

/// マクロの置き場所(SD)。
pub fn dir() -> std::path::PathBuf {
    crate::sd_cache_dir().join("macros")
}

/// ファイル名(拡張子なし)。英数字・ハイフン・下線だけの名前はそのまま使う。
/// 日本語などを含む名前は、英数字の部分に名前から求めた 8 桁を足す(同じ名前なら同じファイル名)。空なら None。
pub fn file_stem(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let ok = |c: &char| c.is_ascii_alphanumeric() || *c == '-' || *c == '_';
    if name.chars().all(|c| ok(&c)) {
        return Some(name.chars().take(24).collect());
    }
    let ascii: String = name.chars().filter(ok).take(15).collect();
    let h = name.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193));
    Some(if ascii.is_empty() { format!("m{h:08x}") } else { format!("{ascii}-{h:08x}") })
}

/// 決まったファイル名で保存する(読み込んだマクロを直したときは、名前を変えても同じファイルに上書きする)。
pub fn save_as(m: &Macro, stem: &str) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let p = dir().join(format!("{stem}.json"));
    std::fs::write(&p, serde_json::to_string_pretty(m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(p)
}

/// SD に保存したマクロの名前(ファイル名)の一覧。
pub fn list() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir())
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(String::from))
                .filter(|n| !n.ends_with(".history"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// SD に保存したマクロの (ファイル名, 表示する名前) の一覧。名前は日本語のこともある。
pub fn list_named() -> Vec<(String, String)> {
    list()
        .into_iter()
        .map(|stem| {
            let name = load(&stem).ok().map(|m| m.name).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| stem.clone());
            (stem, name)
        })
        .collect()
}

pub fn load(stem: &str) -> Result<Macro, String> {
    let b = std::fs::read(dir().join(format!("{stem}.json"))).map_err(|e| e.to_string())?;
    serde_json::from_slice(&b).map_err(|e| e.to_string())
}

pub fn remove(stem: &str) {
    let _ = std::fs::remove_file(dir().join(format!("{stem}.json")));
    let _ = std::fs::remove_file(dir().join(format!("{stem}.history.json")));
}

/// 1 日分の成績(本線 6 点とボックス 24 点を、当てはまるレースで 100 円ずつ買ったとき)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DayResult {
    pub races: u32,
    pub line_hits: u32,
    pub line_ret: f64,
    pub box_hits: u32,
    pub box_ret: f64,
    /// 当てはまったレースの、本線の的中確率の合計(的中の目安の線に使う)。古い記録にはない。
    #[serde(default)]
    pub p_sum: f64,
}

impl DayResult {
    pub fn add(&mut self, o: &DayResult) {
        self.p_sum += o.p_sum;
        self.races += o.races;
        self.line_hits += o.line_hits;
        self.line_ret += o.line_ret;
        self.box_hits += o.box_hits;
        self.box_ret += o.box_ret;
    }
    pub fn line_roi(&self) -> f64 {
        if self.races == 0 { 0.0 } else { self.line_ret / (6.0 * self.races as f64) * 100.0 }
    }
    pub fn box_roi(&self) -> f64 {
        if self.races == 0 { 0.0 } else { self.box_ret / (24.0 * self.races as f64) * 100.0 }
    }
}

/// 日ごとの成績の記録(SD、マクロごとに 1 ファイル): 日付 → その日の成績。同じ日は上書きする。
pub fn history(stem: &str) -> BTreeMap<String, DayResult> {
    std::fs::read(dir().join(format!("{stem}.history.json")))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// その日の成績を記録に足す。中身が同じなら書かない(SD への書き込みは、成績が変わったときだけ)。
pub fn record(stem: &str, ymd: &str, r: &DayResult) {
    let mut h = history(stem);
    if h.get(ymd) == Some(r) {
        return;
    }
    h.insert(ymd.to_string(), *r);
    if std::fs::create_dir_all(dir()).is_ok() {
        let _ = std::fs::write(dir().join(format!("{stem}.history.json")), serde_json::to_string(&h).unwrap_or_default());
    }
}

// ---------- サンプル ----------

/// 使い方の例のマクロ(儲かる条件ではない)。
pub fn samples() -> Vec<Macro> {
    let c = |field, op, value| Cond { field, op, value, or: false, open: 0, close: 0 };
    vec![
        Macro {
            name: "1号艇A1で本命".into(),
            conds: vec![c(Field::BoatGrade(0), Op::Eq, 0.0), c(Field::TopBoat, Op::Eq, 1.0), c(Field::TopWin, Op::Ge, 60.0)],
            actions: Actions { list: true, notify: false, mark: true, tally: true },
        },
        Macro {
            name: "黄色の★".into(),
            conds: vec![c(Field::Yellow, Op::Eq, 1.0), c(Field::Star, Op::Ge, 3.0)],
            actions: Actions { list: true, notify: false, mark: true, tally: true },
        },
        Macro {
            name: "17時以降★4".into(),
            conds: vec![c(Field::Hour, Op::Ge, 17.0), c(Field::Star, Op::Ge, 4.0)],
            actions: Actions { list: true, notify: true, mark: true, tally: true },
        },
    ]
}

/// マクロをコピーする。名前は「〇〇のコピー」(同じ名前があれば番号を足す)。成績の記録はコピーしない。
/// 新しいファイル名を返す。
pub fn copy(stem: &str) -> Result<String, String> {
    let mut m = load(stem)?;
    let base = if m.name.trim().is_empty() { stem.to_string() } else { m.name.trim().to_string() };
    for n in 1..100 {
        let name = if n == 1 { format!("{base}のコピー") } else { format!("{base}のコピー{n}") };
        let name: String = name.chars().rev().take(crate::name_input::MAX).collect::<Vec<_>>().into_iter().rev().collect();
        let Some(new) = file_stem(&name) else { continue };
        if !exists(&new) {
            m.name = name;
            save_as(&m, &new)?;
            return Ok(new);
        }
    }
    Err("コピーの名前が見つかりません".into())
}

/// サンプルのファイルか。サンプルは書き換えず、消さない。
pub fn is_sample(stem: &str) -> bool {
    samples().iter().any(|m| file_stem(&m.name).as_deref() == Some(stem))
}

/// SD にそのファイル名のマクロがあるか。
pub fn exists(stem: &str) -> bool {
    dir().join(format!("{stem}.json")).exists()
}

/// 初めて起動したときだけ、サンプルを SD のマクロのフォルダに入れる(同じ名前のファイルは上書きしない)。
/// 印のファイル(.samples)を残すので、利用者が消したサンプルは戻さない。
pub fn install_samples() {
    let mark = dir().join(".samples");
    if mark.exists() || std::fs::create_dir_all(dir()).is_err() {
        return;
    }
    for m in samples() {
        let Some(stem) = file_stem(&m.name) else { continue };
        let p = dir().join(format!("{stem}.json"));
        if !p.exists() {
            let _ = std::fs::write(&p, serde_json::to_string_pretty(&m).unwrap_or_default());
        }
    }
    let _ = std::fs::write(mark, "1");
}

// ---------- 共有コード ----------
//
// マクロを、打ち込める短い文字列にする: "KM1-" に続けて、Crockford の base32(0-9 と、I L O U を除く A-Z)を
// 4 文字ずつハイフンで区切る(比べ方のバイトには、OR でつなぐ印とかっこの数も入れる)。中身は、版(1)、動き(4 ビット)、名前の長さと名前(UTF-8)、条件の数と、条件ごとの
// 項目の番号・比べ方・値(値は刻みが 1 未満なら 10 倍した整数)、最後に全体の和(1 バイト)。

const B32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const SHARE_PREFIX: &str = "KM1-";

fn value_int(f: Field, v: f64) -> i32 {
    match kind(f) {
        Kind::Num(_, _, s) if s < 1.0 => (v * 10.0).round() as i32,
        _ => v.round() as i32,
    }
}

fn value_from_int(f: Field, n: i32) -> f64 {
    match kind(f) {
        Kind::Num(_, _, s) if s < 1.0 => n as f64 / 10.0,
        _ => n as f64,
    }
}

pub fn share_code(m: &Macro) -> String {
    let fields = all_fields();
    let mut b: Vec<u8> = vec![1];
    let a = &m.actions;
    b.push((a.list as u8) | (a.notify as u8) << 1 | (a.mark as u8) << 2 | (a.tally as u8) << 3);
    // 名前は UTF-8 のまま入れる(日本語も読める)。長いときは 60 バイトまでで、文字の途中では切らない。
    let mut name: Vec<u8> = vec![];
    for ch in m.name.trim().chars() {
        let mut buf = [0u8; 4];
        let e = ch.encode_utf8(&mut buf).as_bytes();
        if name.len() + e.len() > 60 {
            break;
        }
        name.extend_from_slice(e);
    }
    b.push(name.len() as u8);
    b.extend(&name);
    b.push(m.conds.len().min(255) as u8);
    for c in m.conds.iter().take(255) {
        b.push(fields.iter().position(|f| *f == c.field).unwrap_or(0) as u8);
        // 比べ方(下 2 ビット)、OR でつなぐか(0x04)、「(」の数(0x18)、「)」の数(0x60)
        let op = match c.op { Op::Eq => 0, Op::Ne => 1, Op::Ge => 2, Op::Le => 3 };
        b.push(op | (c.or as u8) << 2 | (c.open.min(3)) << 3 | (c.close.min(3)) << 5);
        b.extend((value_int(c.field, c.value).clamp(0, 65535) as u16).to_be_bytes());
    }
    let sum = b.iter().fold(0u8, |a, x| a.wrapping_add(*x));
    b.push(sum);
    // base32
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = String::new();
    for x in b {
        bits = (bits << 8) | x as u32;
        n += 8;
        while n >= 5 {
            out.push(B32[((bits >> (n - 5)) & 31) as usize] as char);
            n -= 5;
        }
    }
    if n > 0 {
        out.push(B32[((bits << (5 - n)) & 31) as usize] as char);
    }
    let grouped: Vec<String> = out.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
    format!("{SHARE_PREFIX}{}", grouped.join("-"))
}

/// 共有コードを読む。ハイフン・空白・大文字小文字は問わない(O は 0、I と L は 1 として読む)。
pub fn from_share_code(code: &str) -> Result<Macro, &'static str> {
    let up: String = code
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| match c { 'O' => '0', 'I' | 'L' => '1', c => c })
        .collect();
    let body = up.strip_prefix("KM1").ok_or("KM1 で始まるコードではありません")?;
    let mut bits = 0u32;
    let mut n = 0;
    let mut b: Vec<u8> = vec![];
    for ch in body.chars() {
        let v = B32.iter().position(|x| *x as char == ch).ok_or("使えない文字があります")? as u32;
        bits = (bits << 5) | v;
        n += 5;
        if n >= 8 {
            b.push(((bits >> (n - 8)) & 255) as u8);
            n -= 8;
        }
    }
    let (&sum, data) = b.split_last().ok_or("コードが短すぎます")?;
    if data.iter().fold(0u8, |a, x| a.wrapping_add(*x)) != sum {
        return Err("コードが正しくありません(打ち間違い)");
    }
    let mut i = 0;
    let mut take = |k: usize| -> Result<&[u8], &'static str> {
        let s = data.get(i..i + k).ok_or("コードが短すぎます")?;
        i += k;
        Ok(s)
    };
    if take(1)?[0] != 1 {
        return Err("この版では読めないコードです");
    }
    let a = take(1)?[0];
    let actions = Actions { list: a & 1 != 0, notify: a & 2 != 0, mark: a & 4 != 0, tally: a & 8 != 0 };
    let nl = take(1)?[0] as usize;
    let name = String::from_utf8(take(nl)?.to_vec()).map_err(|_| "名前が読めません")?;
    let nc = take(1)?[0] as usize;
    let fields = all_fields();
    let mut conds = vec![];
    for _ in 0..nc {
        let c = take(4)?;
        let field = *fields.get(c[0] as usize).ok_or("知らない項目があります")?;
        if c[1] & 0x80 != 0 {
            return Err("知らない比べ方があります");
        }
        let (or, open, close) = (c[1] & 4 != 0, (c[1] >> 3) & 3, (c[1] >> 5) & 3);
        let op = match c[1] & 3 { 0 => Op::Eq, 1 => Op::Ne, 2 => Op::Ge, 3 => Op::Le, _ => return Err("知らない比べ方があります") };
        let value = value_from_int(field, u16::from_be_bytes([c[2], c[3]]) as i32);
        conds.push(Cond { field, op, value, or, open, close });
    }
    Ok(Macro { name, conds, actions })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that point HOME at a scratch folder run one at a time.
    static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use crate::data::Boat;

    fn race() -> Race {
        let boat = |g: &str, nw: f64| Some(Boat { grade: g.into(), nw, lw: 5.0, motor2: 42.0, boat2: 30.0, age: 30.0, weight: 52.0, ..Default::default() });
        Race {
            venue: 24,
            rno: 11,
            name: "準優勝戦".into(),
            deadline: "15:42".into(),
            day: 5,
            venue_zero: 0.0,
            boats: vec![boat("A1", 7.1), boat("B1", 5.0), boat("A2", 6.0), boat("B1", 4.0), boat("B2", 3.0), boat("B1", 4.5)],
        }
    }

    fn pred(perms: &[[usize; 3]]) -> Prediction {
        // boat 1 wins with 60%, the rest share the remainder
        let p: Vec<f64> = perms.iter().map(|c| if c[0] == 0 { 0.6 / 20.0 } else { 0.4 / 100.0 }).collect();
        Prediction { p, top3: [0.9, 0.5, 0.5, 0.4, 0.4, 0.3], four: vec![0, 1, 2, 3], line: vec![0], p_line: 0.33, p_box: 0.6, star: 4, b1: true }
    }

    #[test]
    fn conditions_read_the_race_the_prediction_and_the_boats() {
        let perms = crate::model::perms();
        let (r, p) = (race(), pred(&perms));
        let v = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms };
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        assert!(v.matches_cond(&c(Field::Star, Op::Ge, 4.0)));
        assert!(!v.matches_cond(&c(Field::Star, Op::Ge, 5.0)));
        assert!(v.matches_cond(&c(Field::Yellow, Op::Eq, 1.0)));
        assert!(v.matches_cond(&c(Field::Venue, Op::Eq, 23.0))); // 大村 = 24 = index 23
        assert!(v.matches_cond(&c(Field::RaceNo, Op::Ge, 10.0)));
        assert!(v.matches_cond(&c(Field::Hour, Op::Eq, 15.0)));
        assert!(v.matches_cond(&c(Field::Grade, Op::Eq, 1.0)));
        assert!(v.matches_cond(&c(Field::Class, Op::Eq, 1.0))); // 準優
        assert!(v.matches_cond(&c(Field::Day, Op::Ge, 5.0)));
        assert!(v.matches_cond(&c(Field::PLine, Op::Ge, 30.0)));
        assert!(v.matches_cond(&c(Field::TopWin, Op::Ge, 60.0)));
        assert!(v.matches_cond(&c(Field::TopBoat, Op::Eq, 1.0)));
        assert!(v.matches_cond(&c(Field::InFour, Op::Eq, 4.0)));
        assert!(v.matches_cond(&c(Field::InFour, Op::Ne, 6.0)));
        assert!(v.matches_cond(&c(Field::BoatGrade(0), Op::Eq, 0.0))); // 1号艇 A1
        assert!(!v.matches_cond(&c(Field::BoatGrade(1), Op::Eq, 0.0)));
        assert!(v.matches_cond(&c(Field::NatWin(0), Op::Ge, 7.0)));
        assert!(v.matches_cond(&c(Field::Motor2(0), Op::Ge, 40.0)));
        assert!(v.matches_cond(&c(Field::WinProb(0), Op::Ge, 55.0)));
        // all conditions must hold; an empty macro matches nothing
        let m = Macro { name: "t".into(), conds: vec![c(Field::Star, Op::Ge, 4.0), c(Field::BoatGrade(0), Op::Eq, 0.0)], actions: Actions::default() };
        assert!(v.matches(&m));
        assert!(!v.matches(&Macro { conds: vec![], ..m.clone() }));
        // OR: AND を先に計算する。T=成り立つ、F=成り立たない
        let t = c(Field::Star, Op::Ge, 4.0);
        let f = c(Field::Star, Op::Ge, 5.0);
        let or = |mut x: Cond| {
            x.or = true;
            x
        };
        let mm = |conds: Vec<Cond>| Macro { conds, ..m.clone() };
        assert!(v.matches(&mm(vec![f.clone(), or(t.clone())]))); // F OR T
        assert!(!v.matches(&mm(vec![f.clone(), or(f.clone())]))); // F OR F
        assert!(v.matches(&mm(vec![t.clone(), f.clone(), or(t.clone())]))); // (T AND F) OR T
        assert!(!v.matches(&mm(vec![t.clone(), f.clone(), or(t.clone()), f.clone()]))); // (T AND F) OR (T AND F)
        assert!(v.matches(&mm(vec![f.clone(), or(t.clone()), t.clone()]))); // F OR (T AND T)
        assert!(v.matches(&mm(vec![or(t.clone())]))); // 1 つ目の OR は使わない
        // かっこ
        let p = |mut x: Cond, open: u8, close: u8| {
            x.open = open;
            x.close = close;
            x
        };
        // T AND (F OR T) = T、(T AND F) OR T = T、F AND (T OR T) = F
        assert!(v.matches(&mm(vec![t.clone(), p(f.clone(), 1, 0), p(or(t.clone()), 0, 1)])));
        assert!(!v.matches(&mm(vec![f.clone(), p(t.clone(), 1, 0), p(or(t.clone()), 0, 1)])));
        // かっこが無ければ F AND T OR T = (F AND T) OR T = T。かっこで答えが変わる
        assert!(v.matches(&mm(vec![f.clone(), t.clone(), or(t.clone())])));
        // 入れ子: ((F OR T) AND T) = T、(F OR (T AND F)) = F
        assert!(v.matches(&mm(vec![p(f.clone(), 2, 0), p(or(t.clone()), 0, 1), p(t.clone(), 0, 1)])));
        assert!(!v.matches(&mm(vec![p(f.clone(), 1, 0), p(or(t.clone()), 1, 0), p(f.clone(), 0, 2)])));
        // かっこが合わないときは当てはまらない
        assert!(!v.matches(&mm(vec![p(t.clone(), 1, 0), t.clone()])));
        assert!(!v.matches(&mm(vec![p(t.clone(), 0, 1), p(t.clone(), 1, 0)])));
        assert!(parens_ok(&[p(t.clone(), 1, 0), p(t.clone(), 0, 1)]));
        // without a prediction, conditions on the prediction do not hold
        let nv = RaceView { race: &r, pred: None, grade: "G1", perms: &perms };
        assert!(!nv.matches_cond(&c(Field::Star, Op::Ge, 1.0)));
        assert!(nv.matches_cond(&c(Field::RaceNo, Op::Eq, 11.0)));
    }

    #[test]
    fn values_step_within_their_range_and_choices_wrap() {
        let mut s = Cond::new(Field::Star);
        for _ in 0..10 {
            s.step(1);
        }
        assert_eq!(s.value, 5.0);
        let mut g = Cond::new(Field::Grade);
        g.step(-1);
        assert_eq!(g.value_text(), "一般");
        let mut f = Cond::new(Field::Star);
        f.next_field(-1);
        assert_eq!(f.field, Field::WinProb(5));
        let mut o = Cond::new(Field::Yellow);
        o.next_op(1);
        assert_eq!(o.op, Op::Ne);
        assert_eq!(Cond::new(Field::NatWin(2)).text(), "3号艇の全国勝率 6.0以上");
    }

    #[test]
    fn a_macro_survives_its_share_code_and_typos_are_caught() {
        let m = Macro {
            name: "A1in1".into(),
            conds: vec![
                Cond { field: Field::Star, op: Op::Ge, value: 4.0, or: false, open: 0, close: 0 },
                Cond { field: Field::BoatGrade(0), op: Op::Eq, value: 0.0, or: false, open: 0, close: 0 },
                Cond { field: Field::NatWin(2), op: Op::Le, value: 5.5, or: false, open: 0, close: 0 },
                Cond { field: Field::Venue, op: Op::Ne, value: 23.0, or: false, open: 0, close: 0 },
            ],
            actions: Actions { list: true, notify: true, mark: false, tally: true },
        };
        let code = share_code(&m);
        assert!(code.starts_with("KM1-") && code.len() < 60, "{code}");
        assert_eq!(from_share_code(&code).unwrap(), m);
        // lower case, spaces and O/I/L are read too
        let loose = code.to_ascii_lowercase().replace('-', " ").replace('0', "o").replace('1', "l");
        assert_eq!(from_share_code(&loose).unwrap(), m);
        // a changed character is caught by the sum (or the decoding)
        let mut bad: Vec<char> = code.chars().collect();
        let k = 8;
        bad[k] = if bad[k] == 'A' { 'B' } else { 'A' };
        assert!(from_share_code(&bad.into_iter().collect::<String>()).is_err());
        assert!(from_share_code("XYZ").is_err());
        // OR でつないだ条件も渡る
        let mut o = m.clone();
        o.conds[1].or = true;
        o.conds[0].open = 3;
        o.conds[1].close = 3;
        assert_eq!(from_share_code(&share_code(&o)).unwrap(), o);
        // 日本語の名前もそのまま渡る
        let jp = Macro { name: "1号艇の本命".into(), ..m.clone() };
        assert_eq!(from_share_code(&share_code(&jp)).unwrap(), jp);
        // 長すぎる名前は文字の途中で切らない
        let long = Macro { name: "あ".repeat(40), ..m };
        assert_eq!(from_share_code(&share_code(&long)).unwrap().name, "あ".repeat(20));
    }

    #[test]
    fn a_received_file_is_listed_loaded_and_a_broken_one_is_refused() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("km-macro-{}", std::process::id()));
        let d = home.join(".local/share/kyoteimania/macros");
        std::fs::create_dir_all(&d).unwrap();
        // SAFETY of the test: only this test reads HOME for the macro folder
        std::env::set_var("HOME", &home);
        let m = Macro { name: "fromfriend".into(), ..Default::default() };
        std::fs::write(d.join("fromfriend.json"), serde_json::to_string(&m).unwrap()).unwrap();
        std::fs::write(d.join("fromfriend.history.json"), "{}").unwrap();
        std::fs::write(d.join("broken.json"), "{not json").unwrap();
        assert_eq!(list(), vec!["broken".to_string(), "fromfriend".to_string()]);
        assert_eq!(load("fromfriend").unwrap(), m);
        assert!(load("broken").is_err());
        // 日本語の名前: ファイル名は英数字、一覧には日本語の名前を出す
        let jp = Macro { name: "本命狙い".into(), ..Default::default() };
        let path = save_as(&jp, &file_stem("本命狙い").unwrap()).unwrap();
        assert!(path.file_name().unwrap().to_str().unwrap().is_ascii());
        let named = list_named();
        assert!(named.iter().any(|(st, n)| n == "本命狙い" && Some(st.clone()) == file_stem("本命狙い")), "{named:?}");
        assert!(named.iter().any(|(st, n)| st == "broken" && n == "broken"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn samples_are_valid_installed_once_and_not_restored_after_removal() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for m in samples() {
            assert!(file_stem(&m.name).is_some_and(|s| s.is_ascii()));
            assert!(!m.conds.is_empty());
            assert_eq!(from_share_code(&share_code(&m)).unwrap(), m);
        }
        let home = std::env::temp_dir().join(format!("km-samples-{}", std::process::id()));
        std::env::set_var("HOME", &home);
        install_samples();
        let mut names: Vec<String> = list_named().into_iter().map(|(_, n)| n).collect();
        names.sort();
        assert_eq!(names, vec!["17時以降★4", "1号艇A1で本命", "黄色の★"]);
        remove(&file_stem("17時以降★4").unwrap());
        install_samples();
        assert_eq!(list().len(), 2);
        assert!(is_sample(&file_stem("黄色の★").unwrap()));
        assert!(!is_sample("mine"));
        // 名前を変えても、決まったファイルに上書きする
        let mut m = load(&file_stem("黄色の★").unwrap()).unwrap();
        m.name = "自分用".into();
        save_as(&m, "mine").unwrap();
        m.name = "自分用2".into();
        save_as(&m, "mine").unwrap();
        assert_eq!(load("mine").unwrap().name, "自分用2");
        assert!(exists("mine") && !exists("nothing"));
        // コピー: サンプルからもでき、2 回目は番号が付く
        let y = file_stem("黄色の★").unwrap();
        let c1 = copy(&y).unwrap();
        let c2 = copy(&y).unwrap();
        assert_eq!(load(&c1).unwrap().name, "黄色の★のコピー");
        assert_eq!(load(&c2).unwrap().name, "黄色の★のコピー2");
        assert_eq!(load(&c1).unwrap().conds, load(&y).unwrap().conds);
        assert!(!is_sample(&c1));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn names_become_safe_file_names_and_results_add_up() {
        assert_eq!(file_stem("In1A1"), Some("In1A1".into()));
        assert_eq!(file_stem("  "), None);
        // 日本語や記号を含む名前: 英数字の部分 + 名前から求めた 8 桁。同じ名前なら同じ、違う名前なら違う
        let a1 = file_stem("1号艇A1").unwrap();
        assert!(a1.starts_with("1A1-") && a1.len() == 12, "{a1}");
        assert_eq!(file_stem("1号艇A1"), Some(a1.clone()));
        assert_ne!(file_stem("1号艇A2"), Some(a1));
        let jp = file_stem("本命狙い").unwrap();
        assert!(jp.starts_with('m') && jp.len() == 9 && jp.is_ascii(), "{jp}");
        assert!(file_stem("my rule/1").unwrap().starts_with("myrule1-"));
        let mut a = DayResult { races: 2, line_hits: 1, line_ret: 9.0, box_hits: 1, box_ret: 30.0, p_sum: 0.0 };
        a.add(&DayResult { races: 2, line_hits: 0, line_ret: 0.0, box_hits: 0, box_ret: 0.0, p_sum: 0.0 });
        assert_eq!(a.races, 4);
        assert!((a.line_roi() - 37.5).abs() < 1e-9);
        assert!((a.box_roi() - 31.25).abs() < 1e-9);
    }
}
