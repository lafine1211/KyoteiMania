//! マクロ: 利用者が端末の画面で組む条件と、条件に合ったレースへの動き。SD に名前を付けて保存し、読み込む。
//!
//! 条件は「項目・比べ方・値」の組で、すべてを満たすレースが当てはまる(AND)。項目は前日に分かる情報だけ
//! (番組表、予想、節のグレード)。動きは、一覧の絞り込み、当てはまるレースの締切前の通知、一覧の印、成績の集計。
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
    /// 軸の艇番: 4艇の中で、1着の確率が最も高い艇。
    Axis,
    /// 上位3艇に入る艇番(詳細の画面の「3着内%」の大きい 3 艇)。
    InTop3,
    /// 4艇の絞れ具合: 詳細の画面の「3着内%」を大きい順に並べたときの、4位と5位の差。
    Spread45,
    /// 4位と、下位2艇(5・6位)の平均との差。
    Spread4B,
    /// 下位2艇(5・6位)の3着以内の確率の平均。
    Bottom2,
    /// 軸が1着で、2・3着が4艇の残りの 3 艇、の 6 通りの確率の合計。
    AxisLine,
    /// 廃止: 本日の目安(全レース)。古いマクロと共有コードを読むために残す(`migrate` で読み替える)。
    DayGuide,
    /// 廃止: 本日の目安(黄色の★)。同じ扱い。
    YellowGuide,
    // ---- 直前情報の項目(直前情報を取ったレースだけ。取っていないレースは、条件を満たさない) ----
    /// 展示タイム(秒)。
    Exh(Lane),
    /// 展示タイムの順位(1 が最速。6 艇ぶんそろったときだけ)。
    ExhRank(Lane),
    /// 風速(m、直前情報)。
    Wind,
    /// 波高(cm、直前情報)。
    Wave,
    /// 安定板を使うレース。
    Stab,
    /// 展示で、進入が枠なりでない。
    Changed,
    /// 直前の予想の★の数。
    DStar,
    /// 直前の予想の本線の確率(%)。
    DPLine,
    /// 厳選の点数(0 は厳選なし。確率 12% 以上の買い目を、確率の高い順に最大 2 点)。
    Picks,
    /// 直前の予想の厳選の点数。
    DPicks,
    /// 黄色の★の数(0 は黄色の★なし。全レースの上位 5% で 1 つ、4% で 2 つ、3% で 3 つ、2% で 4 つ、1% で 5 つ)。
    YellowN,
    /// 直前の予想の黄色の★の数(前日と同じ割合の決め方)。
    DYellowN,
    /// その艇が 3 着以内に入る確率(%)。詳細の画面の「3着内%」と同じ値。
    Top3Prob(Lane),
    /// 直前の予想で、その艇が 3 着以内に入る確率(%)。
    DTop3Prob(Lane),
    /// 直前の予想で、下位2艇(5・6位)の3着以内の確率の平均。
    DBottom2,
    /// 直前の予想で、上位3艇に入る艇番。
    DInTop3,
    /// 直前の予想で、4位と5位の差。
    DSpread45,
    /// 直前の予想で、4位と、下位2艇(5・6位)の平均との差。
    DSpread4B,
    /// 「3着内%」の大きい順に数えた、その順位の艇の 3着内率(%)。0 が 1位。
    RankProb(Lane),
    /// 直前の予想で、その順位の艇の 3着内率(%)。
    DRankProb(Lane),
    /// A 級(A1・A2)の選手の人数。0 は 6 艇とも B 級。
    ACount,
    /// 直前の予想の厳選の EV(確率 × 確定オッズの見込み。2 点のときは高いほう)。オッズを読んだレースだけ。
    DEv,
}

/// 今までの項目の順(共有コードの項目の番号は、この並びの位置)。
fn legacy_fields() -> Vec<Field> {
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

/// 版 1 の共有コード以降に足した項目。
const NEW_FIELDS: [Field; 8] = [
    Field::Axis, Field::InTop3, Field::Spread45, Field::Spread4B, Field::Bottom2, Field::AxisLine, Field::DayGuide,
    Field::YellowGuide,
];

/// 厳選の項目(共有コードの番号は、直前情報の項目の後ろに続ける)。
const PICK_FIELDS: [Field; 4] = [Field::Picks, Field::DPicks, Field::YellowN, Field::DYellowN];

/// EV の項目(共有コードの番号は、厳選の項目の後ろに続ける)。
const EV_FIELDS: [Field; 1] = [Field::DEv];

/// 直前の予想の順位の項目(前日の InTop3・Spread45・Spread4B・Bottom2 にあたる)。画面で並べる順。
const RANK_FIELDS: [Field; 4] = [Field::DInTop3, Field::DSpread45, Field::DSpread4B, Field::DBottom2];

/// 3 着内率の項目(共有コードの番号は、EV の項目の後ろに続ける。前日の 1〜6 号艇、直前の 1〜6 号艇、直前の順位の項目の順)。
fn top3_fields() -> Vec<Field> {
    (0..6).map(Field::Top3Prob).chain((0..6).map(Field::DTop3Prob)).chain(RANK_FIELDS).collect()
}

/// 順位ごとの 3 着内率の項目(共有コードの番号は、3 着内率の項目の後ろに続ける。前日の 1〜6 位、直前の 1〜6 位の順)。
fn rank_prob_fields() -> Vec<Field> {
    (0..6).map(Field::RankProb).chain((0..6).map(Field::DRankProb)).collect()
}

/// 直前情報の項目(共有コードの番号は、NEW_FIELDS の後ろに続ける。艇ごとの項目は 1〜6 号艇の順)。
fn late_fields() -> Vec<Field> {
    let mut v = vec![Field::Wind, Field::Wave, Field::Stab, Field::Changed, Field::DStar, Field::DPLine];
    for l in 0..6 {
        v.extend([Field::Exh(l), Field::ExhRank(l)]);
    }
    v
}

/// 共有コードの項目の番号の表。今までの項目の番号は変えず、新しい項目は後ろに足す(前に出した共有コードが読めなくなるため)。
fn code_fields() -> Vec<Field> {
    let mut v = legacy_fields();
    v.extend(NEW_FIELDS);
    v.extend(late_fields());
    v.extend(PICK_FIELDS);
    v.extend(EV_FIELDS);
    v.extend(top3_fields());
    v.extend(rank_prob_fields());
    v.push(Field::ACount);
    v
}

/// 項目の順(画面で Z・C で切り替える順)。新しい項目は、4艇に入る艇番の次に並べる。艇ごとの項目は 1〜6 号艇の分を並べる。
pub fn all_fields() -> Vec<Field> {
    let mut v = legacy_fields();
    // 「黄色の★(はい・いいえ)」は、前日の黄色の★の数に替えた(古いマクロは `migrate` で読み替える)
    if let Some(i) = v.iter().position(|f| *f == Field::Yellow) {
        v[i] = Field::YellowN;
    }
    let at = v.iter().position(|f| *f == Field::InFour).map(|i| i + 1).unwrap_or(v.len());
    // 「本日の目安」の 2 つは廃止(番号だけ、古い共有コードを読むために残す)
    for (k, f) in NEW_FIELDS.iter().filter(|f| !matches!(f, Field::DayGuide | Field::YellowGuide)).enumerate() {
        v.insert(at + k, *f);
    }
    // 厳選の点数は、新しい項目の後ろ(直前の予想の点数は、直前の予想の本線の確率の次)
    let at = v.iter().position(|f| *f == Field::AxisLine).map(|i| i + 1).unwrap_or(v.len());
    v.insert(at, Field::Picks);
    v.extend(late_fields());
    let at = v.iter().position(|f| *f == Field::DPLine).map(|i| i + 1).unwrap_or(v.len());
    v.insert(at, Field::DPicks);
    v.insert(at + 1, Field::DEv);
    // 直前の黄色の★の数は、直前の★の数の次
    let at = v.iter().position(|f| *f == Field::DStar).map(|i| i + 1).unwrap_or(v.len());
    v.insert(at, Field::DYellowN);
    // 直前の順位の項目は、直前の厳選の EV の次
    let at = v.iter().position(|f| *f == Field::DEv).map(|i| i + 1).unwrap_or(v.len());
    v.splice(at..at, RANK_FIELDS);
    // A 級の人数は、1 号艇の級の前
    let at = v.iter().position(|f| *f == Field::BoatGrade(0)).unwrap_or(v.len());
    v.insert(at, Field::ACount);
    // 順位ごとの 3 着内率は、5・6位の平均の次
    for (prev, f) in [(Field::Bottom2, Field::RankProb as fn(Lane) -> Field), (Field::DBottom2, Field::DRankProb)] {
        let at = v.iter().position(|x| *x == prev).map(|i| i + 1).unwrap_or(v.len());
        v.splice(at..at, (0..6).map(f));
    }
    // 3 着内率は、同じ艇の 1 着確率と、展示タイムの順位の次
    for l in 0..6 {
        for (prev, f) in [(Field::WinProb(l), Field::Top3Prob(l)), (Field::ExhRank(l), Field::DTop3Prob(l))] {
            let at = v.iter().position(|x| *x == prev).map(|i| i + 1).unwrap_or(v.len());
            v.insert(at, f);
        }
    }
    v
}

/// 廃止した「本日の目安」の値の名前(古い共有コードを読むため)。
pub const LEVELS: [&str; 3] = ["低め", "普段並み", "高め"];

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
        PLine | PBox | TopWin | WinProb(_) | Top3Prob(_) | DTop3Prob(_) => Kind::Num(0.0, 100.0, 5.0),
        TopBoat | InFour | Axis | InTop3 | DInTop3 => Kind::Num(1.0, 6.0, 1.0),
        Spread45 | Spread4B | Bottom2 | DSpread45 | DSpread4B | DBottom2 | RankProb(_) | DRankProb(_) | AxisLine => Kind::Num(0.0, 100.0, 2.0),
        DayGuide | YellowGuide => Kind::Choice(&LEVELS),
        BoatGrade(_) => Kind::Choice(&BOAT_GRADES),
        NatWin(_) | LocalWin(_) => Kind::Num(0.0, 10.0, 0.5),
        Motor2(_) | Boat2(_) => Kind::Num(0.0, 100.0, 5.0),
        Age(_) => Kind::Num(15.0, 70.0, 1.0),
        Weight(_) => Kind::Num(40.0, 70.0, 1.0),
        ACount => Kind::Num(0.0, 6.0, 1.0),
        Exh(_) => Kind::Num(6.0, 7.5, 0.05),
        ExhRank(_) => Kind::Num(1.0, 6.0, 1.0),
        Wind => Kind::Num(0.0, 15.0, 1.0),
        Wave => Kind::Num(0.0, 30.0, 1.0),
        Stab | Changed => Kind::Bool,
        DStar => Kind::Num(1.0, 5.0, 1.0),
        DPLine => Kind::Num(0.0, 100.0, 5.0),
        Picks | DPicks => Kind::Num(0.0, 2.0, 1.0),
        YellowN | DYellowN => Kind::Num(0.0, 5.0, 1.0),
        DEv => Kind::Num(0.0, 3.0, 0.05),
    }
}

/// 項目の名前(画面に出す)。
pub fn field_name(f: Field) -> String {
    use Field::*;
    let lane = |l: Lane| format!("{}号艇の", l + 1);
    match f {
        Star => "前日の★の数".into(),
        Yellow => "黄色の★".into(),
        Venue => "会場".into(),
        RaceNo => "レース番号".into(),
        Hour => "締切の時".into(),
        Grade => "節のグレード".into(),
        Class => "レースの種類".into(),
        Day => "節の日目".into(),
        PLine => "前日の本線の確率(%)".into(),
        PBox => "ボックスの確率(%)".into(),
        TopWin => "本命の1着確率(%)".into(),
        TopBoat => "本命の艇番".into(),
        InFour => "4艇に入る艇番".into(),
        Axis => "軸の艇番".into(),
        InTop3 => "前日の上位3艇に入る艇番".into(),
        DInTop3 => "直前の上位3艇に入る艇番".into(),
        Spread45 => "前日の4位と5位の差(%)".into(),
        DSpread45 => "直前の4位と5位の差(%)".into(),
        Spread4B => "前日の4位と5・6位の差(%)".into(),
        DSpread4B => "直前の4位と5・6位の差(%)".into(),
        Bottom2 => "前日の5・6位の3着内平均(%)".into(),
        DBottom2 => "直前の5・6位の3着内平均(%)".into(),
        AxisLine => "軸1着流しの確率(%)".into(),
        DayGuide => "本日の目安(全レース)".into(),
        YellowGuide => "本日の目安(黄色の★)".into(),
        ACount => "A級の人数(0 は全員B級)".into(),
        BoatGrade(l) => format!("{}級", lane(l)),
        NatWin(l) => format!("{}全国勝率", lane(l)),
        LocalWin(l) => format!("{}当地勝率", lane(l)),
        Motor2(l) => format!("{}モーター2連率", lane(l)),
        Boat2(l) => format!("{}ボート2連率", lane(l)),
        Age(l) => format!("{}年齢", lane(l)),
        Weight(l) => format!("{}体重", lane(l)),
        WinProb(l) => format!("{}1着確率(%)", lane(l)),
        Top3Prob(l) => format!("前日の{}3着内率(%)", lane(l)),
        DTop3Prob(l) => format!("直前の{}3着内率(%)", lane(l)),
        RankProb(n) => format!("前日の{}位の3着内率(%)", n + 1),
        DRankProb(n) => format!("直前の{}位の3着内率(%)", n + 1),
        Exh(l) => format!("{}展示タイム", lane(l)),
        ExhRank(l) => format!("{}展示タイム順位", lane(l)),
        Wind => "風速(m)・直前".into(),
        Wave => "波高(cm)・直前".into(),
        Stab => "安定板使用・直前".into(),
        Changed => "進入が枠なりでない・直前".into(),
        DStar => "直前の★の数".into(),
        DPLine => "直前の本線の確率(%)".into(),
        Picks => "前日の厳選の点数(0 は厳選なし)".into(),
        DPicks => "直前の厳選の点数".into(),
        YellowN => "前日の黄色の★の数(0 はなし)".into(),
        DYellowN => "直前の黄色の★の数".into(),
        DEv => "直前の厳選のEV".into(),
    }
}

/// 直前情報の項目か(取るまでは分からない項目)。
pub fn is_late(f: Field) -> bool {
    matches!(f, Field::Exh(_) | Field::ExhRank(_) | Field::Wind | Field::Wave | Field::Stab | Field::Changed | Field::DStar | Field::DPLine | Field::DPicks | Field::DYellowN | Field::DEv | Field::DTop3Prob(_) | Field::DRankProb(_)) || RANK_FIELDS.contains(&f)
}

impl Macro {
    /// 直前情報の項目を使っているか。
    pub fn uses_late(&self) -> bool {
        self.conds.iter().any(|c| is_late(c.field))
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

/// その項目で使える比べ方。選ぶ値とはい・いいえは = と ≠、数は ≥・≤・=・≠(「以外」)。
pub fn ops(f: Field) -> &'static [Op] {
    match kind(f) {
        Kind::Num(..) => &[Op::Ge, Op::Le, Op::Eq, Op::Ne],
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
                Field::PLine | Field::PBox | Field::TopWin | Field::WinProb(_) | Field::Top3Prob(_) | Field::DTop3Prob(_) => 50.0,
                Field::Spread45 | Field::DSpread45 => 20.0,
                Field::RankProb(n) | Field::DRankProb(n) => [90.0, 70.0, 60.0, 40.0, 24.0, 16.0][n as usize % 6],
                Field::Spread4B | Field::Bottom2 | Field::DSpread4B | Field::DBottom2 | Field::AxisLine => 24.0,
                Field::NatWin(_) | Field::LocalWin(_) => 6.0,
                Field::Motor2(_) | Field::Boat2(_) => 40.0,
                Field::Exh(_) => 6.75,
                Field::Wind => 3.0,
                Field::Wave => 5.0,
                Field::DStar => 4.0,
                Field::YellowN | Field::DYellowN => 1.0,
                Field::DPLine => 50.0,
                Field::Picks | Field::DPicks | Field::ACount => 1.0,
                Field::DEv => 1.0,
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
            Kind::Num(_, _, s) if s < 0.1 => format!("{:.2}", self.value),
            Kind::Num(_, _, s) if s < 1.0 => format!("{:.1}", self.value),
            Kind::Num(..) => format!("{:.0}", self.value),
        }
    }

    #[allow(dead_code)] // 試験とログで使う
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
    /// 直前情報を自動で取り、取れたあとで条件に当てはまったら通知する(直前情報の項目を使うマクロ用)。
    #[serde(default)]
    pub notify_late: bool,
}

impl Default for Actions {
    fn default() -> Self {
        Actions { list: true, notify: false, mark: true, tally: true, notify_late: false }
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

/// 直前情報を取ったレースの値(取るまでは持たない)。直前の予想は、6 艇の展示タイムがそろったときだけ。
#[derive(Clone, Debug, Default)]
pub struct Late {
    /// 出走する艇の展示タイムがそろっているか。そろう前のページは、値が空のまま返る。
    pub done: bool,
    pub et: [Option<f64>; 6],
    pub wind: Option<f64>,
    pub wave: Option<f64>,
    pub stab: bool,
    pub changed: bool,
    pub pred: Option<Prediction>,
    /// 直前の予想の厳選の EV の高いほう(オッズを読んだときだけ。保存しない)。
    pub ev: Option<f64>,
    /// 元の直前情報の取得回数(作り直すかどうかの判断用)。
    pub seq: u32,
}

/// 判定に使う、1 レースの値。
pub struct RaceView<'a> {
    pub race: &'a Race,
    pub pred: Option<&'a Prediction>,
    /// 節のグレード(表の値: SG、G1、G2、G3、Lady、Venus、Rookie、Takumi、Ippan)。
    pub grade: &'a str,
    pub perms: &'a [[usize; 3]],
    /// 直前情報(取っていないレースは None)。
    pub late: Option<&'a Late>,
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
    // 準優勝戦にも 優勝 が入っている。先に 準優 を探す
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
            // 一覧で黄色の★が出るレースは、灰色の★が出ない。灰色の★の条件は、そのレースでは Null(満たさない)
            Star => {
                let p = self.pred?;
                if p.yellow > 0 {
                    return None;
                }
                p.star as f64
            }
            Yellow => (self.pred?.yellow > 0) as u8 as f64,
            YellowN => self.pred?.yellow as f64,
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
            InFour | InTop3 | DInTop3 => return None, // matches_cond() が扱う(値は 1 つでなく集合)
            Axis => self.pred?.axis()? as f64 + 1.0,
            Spread45 => self.pred?.spread()?.0,
            Spread4B => self.pred?.spread()?.1,
            Bottom2 => self.pred?.spread()?.2,
            DSpread45 | DSpread4B | DBottom2 => {
                let late = self.late?;
                if late.et.iter().any(|x| x.is_none()) {
                    return None; // 欠場の艇があるレースには、5・6位がそろわない
                }
                let (d45, d4b, bot) = late.pred.as_ref()?.spread()?;
                match f {
                    DSpread45 => d45,
                    DSpread4B => d4b,
                    _ => bot,
                }
            }
            RankProb(n) => *self.pred?.ranked()?.get(n as usize)?,
            DRankProb(n) => {
                let late = self.late?;
                if late.et.iter().any(|x| x.is_none()) {
                    return None; // 欠場の艇があるレースには、6位までそろわない
                }
                *late.pred.as_ref()?.ranked()?.get(n as usize)?
            }
            AxisLine => {
                let p = self.pred?;
                let ax = p.axis()?;
                pct(self.perms.iter().enumerate().filter(|(_, c)| c[0] == ax && c.iter().all(|j| p.four.contains(j))).map(|(i, _)| p.p[i]).sum())
            }
            DayGuide | YellowGuide => return None, // 廃止(古いマクロは、読み込むときに読み替える)
            ACount => {
                // 級の分からない艇があるときは、数えない
                let mut n = 0;
                for l in 0..6 {
                    match boat(l)?.grade.as_str() {
                        "A1" | "A2" => n += 1,
                        "B1" | "B2" => {}
                        _ => return None,
                    }
                }
                n as f64
            }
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
            // 画面の「3着内%」と同じ、整数にした値で比べる
            Top3Prob(l) => (self.pred?.top3[l as usize] * 100.0).round(),
            DTop3Prob(l) => {
                let late = self.late?;
                late.et[l as usize]?; // 欠場の艇
                (late.pred.as_ref()?.top3[l as usize] * 100.0).round()
            }
            Exh(l) => self.late?.et[l as usize]?,
            ExhRank(l) => {
                let et = &self.late?.et;
                let mine = et[l as usize]?;
                if et.iter().any(|x| x.is_none()) {
                    return None;
                }
                1.0 + et.iter().flatten().filter(|x| **x < mine - 1e-9).count() as f64
            }
            Wind => self.late?.wind?,
            Wave => self.late?.wave?,
            Stab => self.late?.stab as u8 as f64,
            Changed => self.late?.changed as u8 as f64,
            DStar => {
                let p = self.late?.pred.as_ref()?;
                if p.yellow > 0 {
                    return None;
                }
                p.star as f64
            }
            DYellowN => self.late?.pred.as_ref()?.yellow as f64,
            DPLine => pct(self.late?.pred.as_ref()?.p_line),
            Picks => crate::model::pick_count(self.pred?) as f64,
            DPicks => crate::model::pick_count(self.late?.pred.as_ref()?) as f64,
            DEv => self.late?.ev?,
        })
    }

    pub fn matches_cond(&self, c: &Cond) -> bool {
        if matches!(c.field, Field::InFour | Field::InTop3 | Field::DInTop3) {
            let p = if c.field == Field::DInTop3 { self.late.and_then(|l| l.pred.as_ref()) } else { self.pred };
            let Some(p) = p else { return false };
            let boat = (c.value as usize).saturating_sub(1);
            let has = if c.field == Field::InFour { p.four.contains(&boat) } else { p.best3().contains(&boat) };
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
        self.matches_as(m, false)
    }

    /// 直前情報をまだ取っていないレースで、直前情報の条件を「満たすかもしれない」として数えたときに当てはまるか
    /// (自動で直前情報を取りに行くレースを選ぶため)。直前情報を取ったレースは、ふつうの判定と同じ。
    pub fn may_match(&self, m: &Macro) -> bool {
        self.matches_as(m, true)
    }

    fn matches_as(&self, m: &Macro, maybe: bool) -> bool {
        if m.conds.is_empty() || !parens_ok(&m.conds) {
            return false;
        }
        let mut t = vec![];
        for (i, c) in m.conds.iter().enumerate() {
            if i > 0 {
                t.push(if c.or { Tok::Or } else { Tok::And });
            }
            t.extend((0..c.open).map(|_| Tok::Open));
            // まだ分からない直前の項目は「満たすかもしれない」。展示タイムがそろう前も、まだ分からないとして扱う。EV は、直前情報を取っても、オッズを読むまで分からない
            let unknown = is_late(c.field) && (self.late.is_none_or(|l| !l.done) || (c.field == Field::DEv && self.late.is_some_and(|l| l.ev.is_none())));
            t.push(Tok::Val(if maybe && unknown { true } else { self.matches_cond(c) }));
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
    let mut m: Macro = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
    migrate(&mut m);
    Ok(m)
}

/// 前の版にあった「黄色の★(はい・いいえ)」と「本日の目安(黄色の★)」の条件を、前日の黄色の★の数に読み替える。
/// 「黄色の★ はい」は 1 以上、「いいえ」は 0。目安は数に直せないので、1 以上(黄色の★のあるレース)にする。
/// 「本日の目安(全レース)」は、条件がなかったのと同じ選び方になるように読み替える。かっこの数を変えないため、条件は消さない。
/// OR でつながっていれば、その相手と同じ条件に、そうでなければ、予想のある全レースが当てはまる「前日の★の数 1 以上」にする。
pub fn migrate(m: &mut Macro) {
    let of = |c: Option<&Cond>| c.filter(|c| !matches!(c.field, Field::DayGuide | Field::Yellow | Field::YellowGuide)).map(|c| (c.field, c.op, c.value));
    for i in 0..m.conds.len() {
        if m.conds[i].field == Field::DayGuide {
            let prev = if i > 0 && m.conds[i].or { of(m.conds.get(i - 1)) } else { None };
            let next = of(m.conds.get(i + 1).filter(|n| n.or));
            let c = &mut m.conds[i];
            (c.field, c.op, c.value) = prev.or(next).unwrap_or((Field::Star, Op::Ge, 1.0));
        }
    }
    for c in m.conds.iter_mut() {
        match c.field {
            Field::Yellow => {
                let yes = (c.value > 0.5) == (c.op == Op::Eq);
                c.field = Field::YellowN;
                (c.op, c.value) = if yes { (Op::Ge, 1.0) } else { (Op::Eq, 0.0) };
            }
            Field::YellowGuide => {
                c.field = Field::YellowN;
                (c.op, c.value) = (Op::Ge, 1.0);
            }
            _ => {}
        }
    }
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
    /// 当てはまったレースの、本線の的中確率の合計(実際の的中率と比べるために出す)。古い記録にはない。
    #[serde(default)]
    pub p_sum: f64,
    /// 厳選のあるレースの数、そのうち厳選が当たったレースの数、厳選の買い目の数と払戻(100 円ごと)。古い記録にはない。
    #[serde(default)]
    pub pick_races: u32,
    #[serde(default)]
    pub pick_hits: u32,
    #[serde(default)]
    pub pick_tickets: u32,
    #[serde(default)]
    pub pick_ret: f64,
}

impl DayResult {
    pub fn add(&mut self, o: &DayResult) {
        self.p_sum += o.p_sum;
        self.pick_races += o.pick_races;
        self.pick_hits += o.pick_hits;
        self.pick_tickets += o.pick_tickets;
        self.pick_ret += o.pick_ret;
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
    /// 厳選の回収率(買い目 1 点 100 円)。
    pub fn pick_roi(&self) -> f64 {
        if self.pick_tickets == 0 { 0.0 } else { self.pick_ret / self.pick_tickets as f64 * 100.0 }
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

/// 試験で HOME を差し替える間の鍵(HOME はプロセスで 1 つ)。
#[cfg(test)]
pub static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// ---------- サンプル ----------

/// 規定のマクロ。過去の厳選の回収率が、厳選のあるレース全体より高かった条件だけを入れる。
pub fn samples() -> Vec<Macro> {
    let c = |field, op, value| Cond { field, op, value, or: false, open: 0, close: 0 };
    // 前日も直前も★5(一覧で黄色の★が出るレースを含む): (前日の★ 5 または 前日の黄色の★ 1 以上) かつ (直前の★ 5 または 直前の黄色の★ 1 以上)
    let star5_or_yellow = || {
        let g = |field, op, value, or, open, close| Cond { field, op, value, or, open, close };
        vec![
            g(Field::Star, Op::Ge, 5.0, false, 1, 0),
            g(Field::YellowN, Op::Ge, 1.0, true, 0, 1),
            g(Field::DStar, Op::Ge, 5.0, false, 1, 0),
            g(Field::DYellowN, Op::Ge, 1.0, true, 0, 1),
        ]
    };
    let act = |notify| Actions { list: true, notify, mark: true, tally: true, notify_late: false };
    vec![
        // 直前の黄色の★の数(直前情報のあとの予想。★の得点が全レースの上位 2% 以内で 4 つ)
        Macro {
            name: "直前の黄色の★4つ以上".into(),
            conds: vec![c(Field::DYellowN, Op::Ge, 4.0)],
            actions: act(false),
        },
        // 前日の黄色の★の数(★の得点が全レースの上位 5% で 1 つ、4% で 2 つ、3% で 3 つ、2% で 4 つ、1% で 5 つ)
        Macro {
            name: "黄色の★3つ以上".into(),
            conds: vec![c(Field::YellowN, Op::Ge, 3.0)],
            actions: act(false),
        },
        // 前日も直前も、黄色の★が 3 つ以上(★の得点が全レースの上位 3% 以内)
        Macro {
            name: "前日も直前も黄色の★3つ以上".into(),
            conds: vec![c(Field::YellowN, Op::Ge, 3.0), c(Field::DYellowN, Op::Ge, 3.0)],
            actions: act(false),
        },
        // OR とかっこで 1 つにまとめた例: 展示が最速で、前半(1〜8R)で、特選か、モーターが強い(すべて AND。最後の 2 つだけ OR)。
        Macro {
            name: "★5黄色含む×展示最速+前半R+特選/モーター".into(),
            conds: vec![
                star5_or_yellow()[0].clone(),
                star5_or_yellow()[1].clone(),
                star5_or_yellow()[2].clone(),
                star5_or_yellow()[3].clone(),
                c(Field::ExhRank(0), Op::Eq, 1.0),
                c(Field::RaceNo, Op::Le, 8.0),
                Cond { field: Field::Class, op: Op::Eq, value: 2.0, or: false, open: 1, close: 0 },
                Cond { field: Field::Motor2(0), op: Op::Ge, value: 40.0, or: true, open: 0, close: 1 },
            ],
            actions: act(false),
        },
    ]
}

/// 廃止したサンプル(名前と、前の版の中身を読み替えたあとの条件)。端末に残っていて、直していなければ消す。
type SampleConds = Vec<(Field, Op, f64)>;

fn retired_samples() -> Vec<(&'static str, SampleConds)> {
    vec![
        ("黄色★の目安が高め", vec![(Field::YellowN, Op::Ge, 1.0), (Field::YellowN, Op::Ge, 1.0)]),
        ("黄色の★", vec![(Field::YellowN, Op::Ge, 1.0), (Field::Star, Op::Ge, 3.0)]),
        ("4艇に絞れた黄色★", vec![(Field::YellowN, Op::Ge, 1.0), (Field::Spread45, Op::Ge, 20.0)]),
        ("前日も直前も★5", vec![(Field::Star, Op::Ge, 5.0), (Field::DStar, Op::Ge, 5.0)]),
        ("前日も直前も★5で厳選2点", vec![(Field::Star, Op::Ge, 5.0), (Field::DStar, Op::Ge, 5.0), (Field::DPicks, Op::Ge, 2.0)]),
        ("★5×★5展示最速+前半R+特選/モーター", vec![(Field::Star, Op::Ge, 5.0), (Field::DStar, Op::Ge, 5.0), (Field::ExhRank(0), Op::Eq, 1.0), (Field::RaceNo, Op::Le, 8.0), (Field::Class, Op::Eq, 2.0), (Field::Motor2(0), Op::Ge, 40.0)]),
        ("前日も当日も黄色の★", vec![(Field::YellowN, Op::Ge, 1.0), (Field::DYellowN, Op::Ge, 1.0)]),
        ("前日も当日も黄色の★3つ以上", vec![(Field::YellowN, Op::Ge, 3.0), (Field::DYellowN, Op::Ge, 3.0)]),
        ("前日も当日も黄色の★3つ以上・4R除く", vec![(Field::YellowN, Op::Ge, 3.0), (Field::DYellowN, Op::Ge, 3.0), (Field::RaceNo, Op::Le, 3.0), (Field::RaceNo, Op::Ge, 5.0)]),
        // いまのサンプルにはない名前
        ("1号艇A1で本命", vec![(Field::BoatGrade(0), Op::Eq, 0.0), (Field::TopBoat, Op::Eq, 1.0), (Field::TopWin, Op::Ge, 60.0)]),
        ("17時以降★4", vec![(Field::Hour, Op::Ge, 17.0), (Field::Star, Op::Ge, 4.0)]),
        ("前日も直前も黄色の★", vec![(Field::YellowN, Op::Ge, 1.0), (Field::DYellowN, Op::Ge, 1.0)]),
        ("前日も直前も黄色の★3つ以上・4R除く", vec![(Field::YellowN, Op::Ge, 3.0), (Field::DYellowN, Op::Ge, 3.0), (Field::RaceNo, Op::Ne, 4.0)]),
        // 「以外」の比べ方を足す前の版が入れた形(3 以下 または 5 以上)
        ("前日も直前も黄色の★3つ以上・4R除く", vec![(Field::YellowN, Op::Ge, 3.0), (Field::DYellowN, Op::Ge, 3.0), (Field::RaceNo, Op::Le, 3.0), (Field::RaceNo, Op::Ge, 5.0)]),
        ("上位3艇が1〜4号艇", vec![(Field::InTop3, Op::Ne, 5.0), (Field::InTop3, Op::Ne, 6.0)]),
        ("軸1号艇で絞れた", vec![(Field::Axis, Op::Eq, 1.0), (Field::Spread45, Op::Ge, 20.0)]),
        ("前日も直前も★5黄色含む", vec![(Field::Star, Op::Ge, 5.0), (Field::YellowN, Op::Ge, 1.0), (Field::DStar, Op::Ge, 5.0), (Field::DYellowN, Op::Ge, 1.0)]),
        ("前日も直前も★5黄色含む厳選2点", vec![(Field::Star, Op::Ge, 5.0), (Field::YellowN, Op::Ge, 1.0), (Field::DStar, Op::Ge, 5.0), (Field::DYellowN, Op::Ge, 1.0), (Field::DPicks, Op::Ge, 2.0)]),
    ]
}

/// 最初の版(0.5 から)で入れていたサンプル。印のファイルに入れ済みの一覧がない古い印(中身が 1)のときは、これを入れ済みとして扱う。
const FIRST_SAMPLES: [&str; 3] = ["1号艇A1で本命", "黄色の★", "17時以降★4"];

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

/// サンプルを SD のマクロのフォルダに入れる(同じ名前のファイルは上書きしない)。
/// 印のファイル(.samples)に、入れたサンプルのファイル名を 1 行ずつ残すので、利用者が消したサンプルは戻さず、
/// あとの版で足したサンプルだけを入れる。前の版の印(中身が 1)は、最初の 3 つを入れた印として読む。
pub fn install_samples() {
    let mark = dir().join(".samples");
    if std::fs::create_dir_all(dir()).is_err() {
        return;
    }
    let text = std::fs::read_to_string(&mark).ok();
    let mut done: Vec<String> = text.as_deref().unwrap_or("").lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && l != "1").collect();
    if text.as_deref().is_some_and(|t| t.lines().any(|l| l.trim() == "1")) {
        done.extend(FIRST_SAMPLES.iter().filter_map(|n| file_stem(n)));
    }
    // 廃止したサンプルは、直していなければ消す(前の版の中身を読み替えたものと、条件が同じ)
    for (name, want) in retired_samples() {
        let Some(stem) = file_stem(name) else { continue };
        if exists(&stem) && !samples().iter().any(|m| file_stem(&m.name).as_deref() == Some(stem.as_str())) {
            let untouched = load(&stem).is_ok_and(|m| m.conds.iter().map(|c| (c.field, c.op, c.value)).collect::<Vec<_>>() == want);
            if untouched {
                remove(&stem);
            }
        }
    }
    let before = done.len();
    for m in samples() {
        let Some(stem) = file_stem(&m.name) else { continue };
        if done.contains(&stem) {
            continue;
        }
        let p = dir().join(format!("{stem}.json"));
        if !p.exists() {
            let _ = std::fs::write(&p, serde_json::to_string_pretty(&m).unwrap_or_default());
        }
        done.push(stem);
    }
    if text.is_none() || done.len() != before {
        let _ = std::fs::write(mark, done.join("\n") + "\n");
    }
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
        Kind::Num(_, _, s) if s < 0.1 => (v * 100.0).round() as i32,
        Kind::Num(_, _, s) if s < 1.0 => (v * 10.0).round() as i32,
        _ => v.round() as i32,
    }
}

fn value_from_int(f: Field, n: i32) -> f64 {
    match kind(f) {
        Kind::Num(_, _, s) if s < 0.1 => n as f64 / 100.0,
        Kind::Num(_, _, s) if s < 1.0 => n as f64 / 10.0,
        _ => n as f64,
    }
}

pub fn share_code(m: &Macro) -> String {
    let fields = code_fields();
    let mut b: Vec<u8> = vec![1];
    let a = &m.actions;
    b.push((a.list as u8) | (a.notify as u8) << 1 | (a.mark as u8) << 2 | (a.tally as u8) << 3 | (a.notify_late as u8) << 4);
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
    let actions = Actions { list: a & 1 != 0, notify: a & 2 != 0, mark: a & 4 != 0, tally: a & 8 != 0, notify_late: a & 16 != 0 };
    let nl = take(1)?[0] as usize;
    let name = String::from_utf8(take(nl)?.to_vec()).map_err(|_| "名前が読めません")?;
    let nc = take(1)?[0] as usize;
    let fields = code_fields();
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
    let mut m = Macro { name, conds, actions };
    migrate(&mut m);
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HOME を作業用の一時フォルダに向ける試験は、1 つずつ順に動かす。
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
        // 1 号艇が 60% で勝ち、残りを他の艇で分ける
        let p: Vec<f64> = perms.iter().map(|c| if c[0] == 0 { 0.6 / 20.0 } else { 0.4 / 100.0 }).collect();
        Prediction {
            p,
            top3: [0.90, 0.72, 0.60, 0.46, 0.20, 0.12],
            four: vec![0, 1, 2, 3],
            line: vec![0],
            p_line: 0.33,
            p_box: 0.6,
            star: 4,
            yellow: 0,
            // 補正する前の1着の確率は、1 号艇が最も高い
            raw_w1: [0.60, 0.15, 0.10, 0.08, 0.05, 0.02],
        }
    }

    #[test]
    fn a_new_version_adds_only_the_new_samples() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("km-samples-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        // 前の版: 最初の 3 つを入れて、印の中身は 1。利用者が「黄色の★」を消し、自分のマクロを 1 つ持っている
        std::fs::create_dir_all(dir()).unwrap();
        let c = |field, op, value| Cond { field, op, value, or: false, open: 0, close: 0 };
        let old = |name: &str, conds: Vec<Cond>| Macro { name: name.into(), conds, actions: Actions::default() };
        save_as(&old("1号艇A1で本命", vec![c(Field::BoatGrade(0), Op::Eq, 0.0), c(Field::TopBoat, Op::Eq, 1.0), c(Field::TopWin, Op::Ge, 60.0)]), &file_stem("1号艇A1で本命").unwrap()).unwrap();
        // 利用者が直した「17時以降★4」(★5 にした)
        save_as(&old("17時以降★4", vec![c(Field::Hour, Op::Ge, 17.0), c(Field::Star, Op::Ge, 5.0)]), &file_stem("17時以降★4").unwrap()).unwrap();
        // 前の版の「黄色の★」は、利用者が消した(いまのサンプルにはない名前)
        std::fs::write(dir().join(".samples"), "1").unwrap();
        save_as(&Macro { name: "mine".into(), ..Macro::default() }, "mine").unwrap();
        install_samples();
        let names: Vec<String> = list_named().into_iter().map(|(_, n)| n).collect();
        assert!(!names.contains(&"黄色の★".to_string()), "前の版で消したサンプルは戻さない");
        assert!(!names.contains(&"1号艇A1で本命".to_string()), "外したサンプルは、直していなければ消す");
        for n in ["直前の黄色の★4つ以上", "黄色の★3つ以上", "前日も直前も黄色の★3つ以上", "★5黄色含む×展示最速+前半R+特選/モーター", "17時以降★4", "mine"] {
            assert!(names.contains(&n.to_string()), "{n}");
        }
        assert_eq!(names.len(), 6);
        // もう一度起動しても、増えも戻りもしない(印には入れ済みの一覧が残る)
        remove(&file_stem("黄色の★3つ以上").unwrap());
        install_samples();
        assert_eq!(list().len(), 5);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn spread_axis_and_top3_conditions() {
        let perms = crate::model::perms();
        let (r, p) = (race(), pred(&perms));
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        let v = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None };
        // 4位 0.46、5位 0.20、6位 0.12: 差 26、4位と5・6位の平均 0.16 の差 30、5・6位の平均 16
        assert!(v.matches_cond(&c(Field::Spread45, Op::Ge, 26.0)) && !v.matches_cond(&c(Field::Spread45, Op::Ge, 28.0)));
        assert!(v.matches_cond(&c(Field::Spread4B, Op::Ge, 30.0)) && !v.matches_cond(&c(Field::Spread4B, Op::Ge, 32.0)));
        assert!(v.matches_cond(&c(Field::Bottom2, Op::Le, 16.0)) && !v.matches_cond(&c(Field::Bottom2, Op::Le, 14.0)));
        // 軸: 4艇の中で 1着の確率が最大の艇(1号艇)。軸が 1着で、あとの 3 艇が 2・3着の 6 通り = 6 × 0.03
        assert!(v.matches_cond(&c(Field::Axis, Op::Eq, 1.0)) && !v.matches_cond(&c(Field::Axis, Op::Eq, 2.0)));
        assert!(v.matches_cond(&c(Field::AxisLine, Op::Ge, 18.0)) && !v.matches_cond(&c(Field::AxisLine, Op::Ge, 20.0)));
        // 上位3艇: 4艇の並びの先頭 3 艇(1・2・3 号艇)。4号艇は4艇に入るが、上位3艇には入らない
        assert!(v.matches_cond(&c(Field::InTop3, Op::Eq, 3.0)));
        assert!(!v.matches_cond(&c(Field::InTop3, Op::Eq, 4.0)) && v.matches_cond(&c(Field::InTop3, Op::Ne, 4.0)));
        assert!(v.matches_cond(&c(Field::InFour, Op::Eq, 4.0)));
        assert!(!v.matches_cond(&c(Field::InTop3, Op::Eq, 6.0)));
        // 廃止した「本日の目安」は、どのレースにも当てはまらない(読み込むときに読み替える)
        assert!(!v.matches_cond(&c(Field::DayGuide, Op::Eq, 2.0)) && !v.matches_cond(&c(Field::DayGuide, Op::Ne, 2.0)));
        assert!(!v.matches_cond(&c(Field::YellowGuide, Op::Eq, 0.0)) && !v.matches_cond(&c(Field::YellowGuide, Op::Ne, 2.0)));
        // 欠場の艇がいる(下位が 2 艇に満たない)ときは、絞れ具合は分からない
        let mut q = pred(&perms);
        q.top3[5] = 0.0;
        let sv = RaceView { race: &r, pred: Some(&q), grade: "G1", perms: &perms, late: None };
        assert!(!sv.matches_cond(&c(Field::Spread45, Op::Ge, 0.0)));
    }

    /// 直前の EV: オッズを読んだレースだけ値がある。読む前は「満たすかもしれない」(自動でオッズを読むレースを選ぶため)。
    #[test]
    fn the_direct_ev_is_known_only_after_the_odds_are_read() {
        let perms = crate::model::perms();
        let (r, p) = (race(), pred(&perms));
        let m = Macro { name: "EV".into(), conds: vec![Cond { field: Field::DEv, op: Op::Ge, value: 1.0, or: false, open: 0, close: 0 }], actions: Actions::default() };
        fn view<'a>(r: &'a Race, p: &'a Prediction, perms: &'a [[usize; 3]], late: Option<&'a Late>) -> RaceView<'a> {
            RaceView { race: r, pred: Some(p), grade: "G1", perms, late }
        }
        let mut l = Late { done: true, et: [None; 6], wind: None, wave: None, stab: false, changed: false, pred: Some(p.clone()), ev: None, seq: 1 };
        assert!(!view(&r, &p, &perms, None).matches(&m) && view(&r, &p, &perms, None).may_match(&m), "直前情報の前");
        assert!(!view(&r, &p, &perms, Some(&l)).matches(&m) && view(&r, &p, &perms, Some(&l)).may_match(&m), "直前情報のあと、オッズの前");
        l.ev = Some(1.05);
        assert!(view(&r, &p, &perms, Some(&l)).matches(&m) && view(&r, &p, &perms, Some(&l)).may_match(&m));
        l.ev = Some(0.95);
        assert!(!view(&r, &p, &perms, Some(&l)).matches(&m) && !view(&r, &p, &perms, Some(&l)).may_match(&m), "オッズを読んで EV が足りなければ、もう読みに行かない");
        assert_eq!(Cond::new(Field::DEv).value_text(), "1.00");
    }

    #[test]
    fn share_codes_keep_the_old_field_numbers_and_carry_the_new_fields() {
        let f = code_fields();
        assert_eq!((f[0], f[12], f[13], f[60]), (Field::Star, Field::InFour, Field::BoatGrade(0), Field::WinProb(5)), "今までの項目の番号は変えない");
        assert_eq!(f.len(), 61 + NEW_FIELDS.len() + late_fields().len() + PICK_FIELDS.len() + EV_FIELDS.len() + 16 + 12 + 1);
        assert_eq!(&f[61..61 + NEW_FIELDS.len()], &NEW_FIELDS);
        let late_at = 61 + NEW_FIELDS.len();
        assert_eq!(&f[late_at..late_at + late_fields().len()], &late_fields()[..], "直前情報の項目は、そのあとに続ける");
        let pick_at = late_at + late_fields().len();
        assert_eq!(&f[pick_at..pick_at + PICK_FIELDS.len()], &PICK_FIELDS, "厳選の項目は、そのあとに続ける");
        let ev_at = pick_at + PICK_FIELDS.len();
        assert_eq!(&f[ev_at..ev_at + EV_FIELDS.len()], &EV_FIELDS, "EV の項目は、そのあとに続ける");
        let top3_at = ev_at + EV_FIELDS.len();
        assert_eq!(&f[top3_at..top3_at + 16], &top3_fields()[..], "3 着内率の項目は、そのあとに続ける");
        // 画面の並びには、新しい項目が 4艇に入る艇番の次に入り、項目は全部で同じ
        let ui = all_fields();
        // 画面の項目は、共有コードの表より 3 つ少ない(「黄色の★(はい・いいえ)」と「本日の目安」の 2 つは、画面から外した)
        assert_eq!(ui.len(), f.len() - 3);
        assert!(!ui.contains(&Field::Yellow) && !ui.contains(&Field::DayGuide) && !ui.contains(&Field::YellowGuide));
        assert!(ui.contains(&Field::YellowN) && ui.contains(&Field::DYellowN));
        assert_eq!(ui[1], Field::YellowN, "黄色の★の数は、★の数の次");
        assert_eq!(ui[13], Field::Axis);
        assert!(NEW_FIELDS.iter().filter(|x| !matches!(x, Field::DayGuide | Field::YellowGuide)).all(|x| ui.contains(x)));
        assert!(PICK_FIELDS.iter().all(|x| ui.contains(x)));
        let at = ui.iter().position(|x| *x == Field::DPicks).unwrap();
        assert_eq!(ui[at + 1], Field::DEv, "直前の EV は、直前の厳選の点数の次");
        let c = |f, op, value, or| Cond { field: f, op, value, or, open: 0, close: 0 };
        let m = Macro {
            name: "絞れた".into(),
            conds: vec![c(Field::YellowN, Op::Ge, 1.0, false), c(Field::Spread45, Op::Ge, 20.0, false), c(Field::Axis, Op::Eq, 1.0, false),
                        c(Field::InTop3, Op::Ne, 5.0, false), c(Field::Picks, Op::Eq, 2.0, true), c(Field::AxisLine, Op::Ge, 24.0, false)],
            actions: Actions::default(),
        };
        assert_eq!(from_share_code(&share_code(&m)).unwrap(), m);
        // 画面で項目を送ると、全部の項目を一回りして元に戻る
        let mut x = Cond::new(Field::Star);
        for _ in 0..ui.len() {
            x.next_field(1);
        }
        assert_eq!(x.field, Field::Star);
    }

    /// A 級の人数: 「1 以上」で、6 艇とも B 級のレースを外せる。
    #[test]
    fn the_number_of_a_class_racers_is_a_condition() {
        let perms = crate::model::perms();
        let mut r = race(); // A1 B1 A2 B1 B2 B1
        let count = |r: &Race| RaceView { race: r, pred: None, grade: "G1", perms: &perms, late: None }.value(Field::ACount);
        assert_eq!(count(&r), Some(2.0));
        let c = Cond::new(Field::ACount);
        assert_eq!((c.op, c.value), (Op::Ge, 1.0));
        let hit = |r: &Race, c: &Cond| RaceView { race: r, pred: None, grade: "G1", perms: &perms, late: None }.matches_cond(c);
        assert!(hit(&r, &c));
        for b in r.boats.iter_mut().flatten() {
            b.grade = "B1".into();
        }
        assert!(count(&r) == Some(0.0) && !hit(&r, &c) && hit(&r, &Cond { op: Op::Eq, value: 0.0, ..c.clone() }));
        r.boats[3] = None;
        assert!(count(&r).is_none() && !hit(&r, &c), "艇の情報がないレース");
        let m = Macro { conds: vec![c], ..Macro::default() };
        assert!(!m.uses_late());
        assert_eq!(from_share_code(&share_code(&m)).unwrap().conds, m.conds);
        let ui = all_fields();
        assert_eq!(ui[ui.iter().position(|f| *f == Field::ACount).unwrap() + 1], Field::BoatGrade(0));
        assert_eq!(field_name(Field::ACount), "A級の人数(0 は全員B級)");
    }

    /// 差と平均は、画面に出る整数の「3着内%」から計算した値と同じになる。
    #[test]
    fn the_rank_conditions_match_the_numbers_on_the_screen() {
        let perms = crate::model::perms();
        let r = race();
        let mut p = pred(&perms);
        // 画面には 94 63 73 17 18 35 と出る: 4位 35、5位 18、6位 17
        p.top3 = [0.941, 0.632, 0.727, 0.174, 0.176, 0.3535];
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        let mut late = late_values();
        late.pred = Some(p.clone());
        let v = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: Some(&late) };
        for (f, x) in [(Field::Spread45, 17.0), (Field::Spread4B, 17.5), (Field::Bottom2, 17.5), (Field::DSpread45, 17.0), (Field::DSpread4B, 17.5), (Field::DBottom2, 17.5)] {
            assert_eq!(v.value(f), Some(x), "{}", field_name(f));
        }
        assert!(!v.matches_cond(&c(Field::DSpread45, Op::Ge, 18.0)) && v.matches_cond(&c(Field::DBottom2, Op::Le, 18.0)));
        // 順位ごとの値: 平均が 18 以下でも、5位は 18。5位が条件の値以下なら、6位も以下になる
        for (n, x) in [94.0, 73.0, 63.0, 35.0, 18.0, 17.0].into_iter().enumerate() {
            let n = n as Lane;
            assert_eq!((v.value(Field::RankProb(n)), v.value(Field::DRankProb(n))), (Some(x), Some(x)));
            for f in [Field::RankProb(n), Field::DRankProb(n)] {
                let m = Macro { conds: vec![Cond::new(f)], ..Macro::default() };
                assert_eq!(from_share_code(&share_code(&m)).unwrap().conds, m.conds);
                assert_eq!(m.uses_late(), f == Field::DRankProb(n));
                assert!(all_fields().contains(&f));
            }
        }
        assert!(v.matches_cond(&c(Field::DBottom2, Op::Le, 17.5)) && !v.matches_cond(&c(Field::DRankProb(4), Op::Le, 17.0)));
        assert_eq!((field_name(Field::RankProb(4)), field_name(Field::DRankProb(4))), ("前日の5位の3着内率(%)".into(), "直前の5位の3着内率(%)".into()));
        let mut gone = late_values();
        gone.pred = Some(p.clone());
        gone.et[2] = None;
        let g = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: Some(&gone) };
        assert_eq!((g.value(Field::DRankProb(4)), RaceView { late: None, ..g }.value(Field::DRankProb(4))), (None, None));
        // 上位3艇も、画面の 3着内% の大きい 3 艇(4艇の並びには、よらない)
        p.top3 = [0.9, 0.3, 0.6, 0.5, 0.4, 0.3];
        let v = RaceView { late: None, ..RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None } };
        assert!(v.matches_cond(&c(Field::InTop3, Op::Eq, 4.0)) && v.matches_cond(&c(Field::InTop3, Op::Ne, 2.0)));
    }

    #[test]
    fn the_top3_rate_of_each_boat_is_a_condition() {
        let perms = crate::model::perms();
        let r = race();
        let mut p = pred(&perms);
        p.top3 = [0.796, 0.62, 0.5, 0.4, 0.35, 0.334];
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        let none = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None };
        assert!(none.matches_cond(&c(Field::Top3Prob(0), Op::Ge, 80.0)), "画面に 80 と出る艇は、80 以上に入る");
        assert!(!none.matches_cond(&c(Field::Top3Prob(1), Op::Ge, 65.0)));
        assert!(none.matches_cond(&c(Field::Top3Prob(5), Op::Le, 35.0)));
        // 直前の値は、直前の予想から読む。直前情報がないレースと、欠場の艇は、条件を満たさない
        assert!(!none.matches_cond(&c(Field::DTop3Prob(0), Op::Le, 100.0)));
        let mut late = late_values();
        late.pred = Some(Prediction { top3: [0.55, 0.9, 0.5, 0.4, 0.35, 0.0], ..p.clone() });
        late.et[5] = None;
        let v = RaceView { late: Some(&late), ..RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None } };
        assert!(v.matches_cond(&c(Field::DTop3Prob(1), Op::Ge, 90.0)) && !v.matches_cond(&c(Field::DTop3Prob(0), Op::Ge, 60.0)));
        assert!(!v.matches_cond(&c(Field::DTop3Prob(5), Op::Le, 10.0)));
        let m = Macro { name: "3着内".into(), conds: vec![c(Field::Top3Prob(0), Op::Ge, 80.0), c(Field::DTop3Prob(5), Op::Le, 30.0)], actions: Actions::default() };
        assert!(m.uses_late());
        assert_eq!(from_share_code(&share_code(&m)).unwrap(), m);
        // 5・6位の平均は、前日と直前を別の項目で選ぶ
        let mut late = late_values();
        late.pred = Some(Prediction { top3: [0.4, 0.9, 0.25, 0.6, 0.5, 0.35], ..p.clone() });
        let v = RaceView { late: Some(&late), ..RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None } };
        assert!(v.matches_cond(&c(Field::Bottom2, Op::Eq, 34.0)) && v.matches_cond(&c(Field::DBottom2, Op::Eq, 30.0)));
        late.et[5] = None;
        let v = RaceView { late: Some(&late), ..RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None } };
        assert!(!v.matches_cond(&c(Field::DBottom2, Op::Le, 100.0)), "欠場の艇があるレース");
        // 順位の項目は、どれも前日と直前を別に選ぶ。直前は 4位 0.40、5位 0.35、6位 0.25
        late.et[5] = Some(6.95);
        let v = RaceView { late: Some(&late), ..RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None } };
        assert!(v.matches_cond(&c(Field::Spread45, Op::Eq, 5.0)) && v.matches_cond(&c(Field::DSpread45, Op::Eq, 5.0)));
        assert!(v.matches_cond(&c(Field::Spread4B, Op::Eq, 6.0)) && v.matches_cond(&c(Field::DSpread4B, Op::Eq, 10.0)));
        assert!(v.matches_cond(&c(Field::InTop3, Op::Eq, 1.0)) && !v.matches_cond(&c(Field::DInTop3, Op::Eq, 1.0)));
        assert!(v.matches_cond(&c(Field::DInTop3, Op::Eq, 5.0)) && v.matches_cond(&c(Field::DInTop3, Op::Ne, 1.0)));
        for f in RANK_FIELDS {
            let x = Cond::new(f);
            assert!(!none.matches_cond(&x) && !none.matches_cond(&Cond { op: Op::Ne, ..x.clone() }), "直前情報がないレース");
            let m = Macro { conds: vec![x], ..m.clone() };
            assert!(is_late(f) && m.uses_late() && none.may_match(&m));
            assert_eq!(from_share_code(&share_code(&m)).unwrap(), m);
        }
        assert!(is_late(Field::DBottom2) && !is_late(Field::Bottom2));
        assert_eq!((field_name(Field::Bottom2), field_name(Field::DBottom2)), ("前日の5・6位の3着内平均(%)".into(), "直前の5・6位の3着内平均(%)".into()));
        let m = Macro { conds: vec![c(Field::DBottom2, Op::Le, 24.0)], ..m };
        assert_eq!(from_share_code(&share_code(&m)).unwrap(), m);
        let ui = all_fields();
        let next = |f| ui[ui.iter().position(|x| *x == f).unwrap() + 1];
        assert_eq!((next(Field::WinProb(2)), next(Field::ExhRank(2))), (Field::Top3Prob(2), Field::DTop3Prob(2)));
    }

    #[test]
    fn conditions_read_the_race_the_prediction_and_the_boats() {
        let perms = crate::model::perms();
        let (r, p) = (race(), pred(&perms));
        let v = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None };
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        assert!(v.matches_cond(&c(Field::Star, Op::Ge, 4.0)));
        assert!(!v.matches_cond(&c(Field::Star, Op::Ge, 5.0)));
        // 黄色の★の項目(廃止した「はい・いいえ」を含む)は、黄色の★が付いたレースだけ
        assert!(!v.matches_cond(&c(Field::Yellow, Op::Eq, 1.0)));
        let mut yp = p.clone();
        yp.yellow = 2;
        let yv = RaceView { race: &r, pred: Some(&yp), grade: "G1", perms: &perms, late: None };
        assert!(yv.matches_cond(&c(Field::Yellow, Op::Eq, 1.0)));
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
        // すべての条件を満たすこと。条件のないマクロは何にも当てはまらない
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
        // 予想がないときは、予想についての条件は満たされない
        let nv = RaceView { race: &r, pred: None, grade: "G1", perms: &perms, late: None };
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
        assert_eq!(f.field, Field::DTop3Prob(5));
        let mut o = Cond::new(Field::Stab);
        o.next_op(1);
        assert_eq!(o.op, Op::Ne);
        assert_eq!(Cond::new(Field::NatWin(2)).text(), "3号艇の全国勝率 6.0以上");
    }

    #[test]
    fn the_retired_yellow_conditions_are_read_as_the_count_of_yellow_stars() {
        let c = |field, op, value| Cond { field, op, value, or: false, open: 0, close: 0 };
        let mut m = Macro {
            name: "古い".into(),
            conds: vec![c(Field::Yellow, Op::Eq, 1.0), c(Field::Yellow, Op::Eq, 0.0), c(Field::Yellow, Op::Ne, 1.0), c(Field::Yellow, Op::Ne, 0.0), c(Field::YellowGuide, Op::Eq, 2.0), c(Field::Star, Op::Ge, 3.0)],
            actions: Actions::default(),
        };
        migrate(&mut m);
        let got: Vec<(Field, Op, f64)> = m.conds.iter().map(|x| (x.field, x.op, x.value)).collect();
        assert_eq!(got, vec![
            (Field::YellowN, Op::Ge, 1.0),
            (Field::YellowN, Op::Eq, 0.0),
            (Field::YellowN, Op::Eq, 0.0),
            (Field::YellowN, Op::Ge, 1.0),
            (Field::YellowN, Op::Ge, 1.0),
            (Field::Star, Op::Ge, 3.0),
        ]);
        // 古い共有コード(黄色の★ はい)も、同じに読み替える
        let old = Macro { name: "x".into(), conds: vec![c(Field::Yellow, Op::Eq, 1.0)], actions: Actions::default() };
        let back = from_share_code(&share_code(&old)).unwrap();
        assert_eq!((back.conds[0].field, back.conds[0].op, back.conds[0].value), (Field::YellowN, Op::Ge, 1.0));
    }

    #[test]
    fn the_retired_day_guide_condition_no_longer_narrows_or_widens_a_macro() {
        let c = |field, op, value, or| Cond { field, op, value, or, open: 0, close: 0 };
        let guide = |or| c(Field::DayGuide, Op::Eq, 2.0, or);
        let read = |conds: Vec<Cond>| {
            let mut m = Macro { name: "古い".into(), conds, actions: Actions::default() };
            // SD のファイルと共有コードの、どちらから読んでも同じ
            let shared = from_share_code(&share_code(&m)).unwrap();
            migrate(&mut m);
            assert_eq!(shared, m);
            m.conds.iter().map(|x| (x.field, x.op, x.value)).collect::<Vec<_>>()
        };
        let (venue, all) = ((Field::RaceNo, Op::Le, 8.0), (Field::Star, Op::Ge, 1.0));
        assert_eq!(read(vec![c(venue.0, venue.1, venue.2, false), guide(false)]), vec![venue, all], "AND: 目安の分だけ、しばりがなくなる");
        assert_eq!(read(vec![c(venue.0, venue.1, venue.2, false), guide(true)]), vec![venue, venue], "OR: 全レースには広がらない");
        assert_eq!(read(vec![guide(false), c(venue.0, venue.1, venue.2, true)]), vec![venue, venue]);
    }

    #[test]
    fn the_retired_guide_sample_is_removed_only_when_untouched() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("km-samples-retire-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        std::fs::create_dir_all(dir()).unwrap();
        let stem = file_stem("黄色★の目安が高め").unwrap();
        // 前の版が入れたままの中身(黄色の★ はい と、本日の目安(黄色の★) 高め)
        let old = r#"{"name":"黄色★の目安が高め","conds":[{"field":"Yellow","op":"Eq","value":1.0},{"field":"YellowGuide","op":"Eq","value":2.0}],"actions":{"list":true,"notify":false,"mark":true,"tally":true,"notify_late":false}}"#;
        std::fs::write(dir().join(format!("{stem}.json")), old).unwrap();
        assert_eq!(load(&stem).unwrap().conds.len(), 2, "読み込むと、黄色の★の数に読み替える");
        install_samples();
        assert!(!exists(&stem), "直していなければ消す");
        // 利用者が直したものは残す
        let mut m = serde_json::from_str::<Macro>(old).unwrap();
        m.conds.push(Cond { field: Field::Star, op: Op::Ge, value: 4.0, or: false, open: 0, close: 0 });
        save_as(&m, &stem).unwrap();
        install_samples();
        assert!(exists(&stem));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_sample_with_three_yellow_stars_on_both_days_needs_both() {
        let perms = crate::model::perms();
        let (r, mut p) = (race(), pred(&perms));
        let m = samples().into_iter().find(|m| m.name == "前日も直前も黄色の★3つ以上").expect("サンプル");
        p.yellow = 3;
        let mut l = Late { done: true, et: [None; 6], wind: None, wave: None, stab: false, changed: false, pred: Some(p.clone()), ev: None, seq: 1 };
        let view = |pre: &Prediction, late: &Late| RaceView { race: &r, pred: Some(pre), grade: "G1", perms: &perms, late: Some(late) }.matches(&m);
        assert!(view(&p, &l), "前日も直前も 3");
        let mut day_of = p.clone();
        day_of.yellow = 2;
        l.pred = Some(day_of);
        assert!(!view(&p, &l), "直前が 2 なら当てはまらない");
        l.pred = Some(p.clone());
        let mut day_before = p.clone();
        day_before.yellow = 2;
        assert!(!view(&day_before, &l), "前日が 2 なら当てはまらない");
        // 直前情報のないレースは、条件を満たさない
        assert!(!RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None }.matches(&m));
    }

    #[test]
    fn the_grey_star_conditions_are_null_where_the_list_shows_yellow_stars() {
        let perms = crate::model::perms();
        let (r, mut p) = (race(), pred(&perms));
        p.star = 5;
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        let ok = |pre: &Prediction, late: Option<&Late>, cond: Cond| RaceView { race: &r, pred: Some(pre), grade: "G1", perms: &perms, late }.matches_cond(&cond);
        // 黄色の★が出ない(灰色の★ 5 のまま)レース: 灰色の★の条件が働く
        assert!(ok(&p, None, c(Field::Star, Op::Eq, 5.0)) && ok(&p, None, c(Field::Star, Op::Ne, 3.0)));
        // 黄色の★が出るレース: 灰色の★は出ないので、どの比べ方でも満たさない(「以外」も)
        let mut yp = p.clone();
        yp.yellow = 1;
        for op in [Op::Ge, Op::Le, Op::Eq, Op::Ne] {
            assert!(!ok(&yp, None, c(Field::Star, op, 5.0)), "{op:?}");
            assert!(!ok(&yp, None, c(Field::Star, op, 3.0)), "{op:?}");
        }
        assert!(ok(&yp, None, c(Field::YellowN, Op::Ge, 1.0)));
        // 直前の★も同じ
        let late_with = |yellow: u8| Late { done: true, et: [None; 6], wind: None, wave: None, stab: false, changed: false, pred: Some(Prediction { yellow, ..p.clone() }), ev: None, seq: 1 };
        let (late_yellow, late_grey) = (late_with(4), late_with(0));
        assert!(!ok(&p, Some(&late_yellow), c(Field::DStar, Op::Ge, 5.0)));
        assert!(ok(&p, Some(&late_yellow), c(Field::DYellowN, Op::Ge, 4.0)));
        assert!(ok(&p, Some(&late_grey), c(Field::DStar, Op::Ge, 5.0)));
        // 「★5(黄色含む)」の条件は、どちらの表示のレースも選ぶ
        let g = |field, op, value, or, open, close| Cond { field, op, value, or, open, close };
        let m = Macro {
            name: "前日も直前も★5黄色含む".into(),
            conds: vec![
                g(Field::Star, Op::Ge, 5.0, false, 1, 0),
                g(Field::YellowN, Op::Ge, 1.0, true, 0, 1),
                g(Field::DStar, Op::Ge, 5.0, false, 1, 0),
                g(Field::DYellowN, Op::Ge, 1.0, true, 0, 1),
            ],
            actions: Actions::default(),
        };
        let matches = |pre: &Prediction, late: &Late| RaceView { race: &r, pred: Some(pre), grade: "G1", perms: &perms, late: Some(late) }.matches(&m);
        assert!(matches(&yp, &late_yellow), "前日も直前も黄色の★が出るレース");
        assert!(matches(&p, &late_grey), "前日も直前も灰色の★ 5 のレース");
        let mut four = p.clone();
        four.star = 4;
        assert!(!matches(&four, &late_grey), "前日が★4(黄色なし)は外れる");
    }

    #[test]
    fn number_fields_can_be_compared_with_not_equal() {
        assert!(ops(Field::RaceNo).contains(&Op::Ne) && ops(Field::Star).contains(&Op::Ne));
        // 項目を選ぶと、比べ方は以上・以下・と同じ・以外の順に回る
        let mut c = Cond::new(Field::RaceNo);
        let mut seen = vec![c.op];
        for _ in 0..4 {
            c.next_op(1);
            seen.push(c.op);
        }
        assert_eq!(seen, vec![Op::Ge, Op::Le, Op::Eq, Op::Ne, Op::Ge]);
        let c = Cond { field: Field::RaceNo, op: Op::Ne, value: 4.0, or: false, open: 0, close: 0 };
        assert_eq!(c.text(), "レース番号 4以外");
        let perms = crate::model::perms();
        let (mut r, p) = (race(), pred(&perms));
        let hits: Vec<u32> = (1..=6)
            .filter(|&n| {
                r.rno = n;
                RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None }.matches_cond(&c)
            })
            .collect();
        assert_eq!(hits, vec![1, 2, 3, 5, 6]);
        // 共有コードにも入る
        let m = Macro { name: "x".into(), conds: vec![c], actions: Actions::default() };
        assert_eq!(from_share_code(&share_code(&m)).unwrap(), m);
    }

    #[test]
    fn samples_renamed_to_say_before_the_race_replace_the_old_names() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("km-samples-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        std::fs::create_dir_all(dir()).unwrap();
        let c = |field, op, value| Cond { field, op, value, or: false, open: 0, close: 0 };
        // 前の版が入れた名前のサンプル(直していない)と、利用者が直したもの
        let old = |name: &str, conds: Vec<Cond>| Macro { name: name.into(), conds, actions: Actions::default() };
        save_as(&old("前日も当日も黄色の★", vec![c(Field::YellowN, Op::Ge, 1.0), c(Field::DYellowN, Op::Ge, 1.0)]), &file_stem("前日も当日も黄色の★").unwrap()).unwrap();
        save_as(&old("前日も当日も黄色の★3つ以上", vec![c(Field::YellowN, Op::Ge, 3.0), c(Field::DYellowN, Op::Ge, 2.0)]), &file_stem("前日も当日も黄色の★3つ以上").unwrap()).unwrap();
        install_samples();
        assert!(!exists(&file_stem("前日も当日も黄色の★").unwrap()), "直していない古い名前は消す");
        assert!(exists(&file_stem("前日も当日も黄色の★3つ以上").unwrap()), "直したものは残す");
        assert!(exists(&file_stem("前日も直前も黄色の★3つ以上").unwrap()));
        // いまはないサンプル: 前の版が入れた形のままなら消す(「4R除く」は、古い「3 以下 または 5 以上」の形も)
        let g = |field, op, value, or, open, close| Cond { field, op, value, or, open, close };
        let r4 = "前日も直前も黄色の★3つ以上・4R除く";
        save_as(&old(r4, vec![c(Field::YellowN, Op::Ge, 3.0), c(Field::DYellowN, Op::Ge, 3.0), g(Field::RaceNo, Op::Le, 3.0, false, 1, 0), g(Field::RaceNo, Op::Ge, 5.0, true, 0, 1)]), &file_stem(r4).unwrap()).unwrap();
        save_as(&old("前日も直前も黄色の★", vec![c(Field::YellowN, Op::Ge, 1.0), c(Field::DYellowN, Op::Ge, 1.0)]), &file_stem("前日も直前も黄色の★").unwrap()).unwrap();
        install_samples();
        assert!(!exists(&file_stem(r4).unwrap()) && !exists(&file_stem("前日も直前も黄色の★").unwrap()), "外したサンプルは消す");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_yellow_count_fields_read_the_day_before_and_the_day_of() {
        let perms = crate::model::perms();
        let (r, mut p) = (race(), pred(&perms));
        p.yellow = 3;
        let v = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None };
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        assert!(v.matches_cond(&c(Field::YellowN, Op::Ge, 3.0)) && !v.matches_cond(&c(Field::YellowN, Op::Ge, 4.0)) && v.matches_cond(&c(Field::YellowN, Op::Eq, 3.0)));
        assert_eq!(field_name(Field::YellowN), "前日の黄色の★の数(0 はなし)");
        assert_eq!(field_name(Field::DYellowN), "直前の黄色の★の数");
        assert!(is_late(Field::DYellowN) && !is_late(Field::YellowN));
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
            actions: Actions { list: true, notify: true, mark: false, tally: true, notify_late: false },
        };
        let code = share_code(&m);
        assert!(code.starts_with("KM1-") && code.len() < 60, "{code}");
        assert_eq!(from_share_code(&code).unwrap(), m);
        // 小文字、空白、O・I・L も読み取れる
        let loose = code.to_ascii_lowercase().replace('-', " ").replace('0', "o").replace('1', "l");
        assert_eq!(from_share_code(&loose).unwrap(), m);
        // 文字が 1 つ変わると、合計(または復号)で見つかる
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
        // SAFETY(試験): マクロのフォルダのために HOME を読むのは、この試験だけ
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
        let mut want: Vec<String> = samples().into_iter().map(|m| m.name).collect();
        want.sort();
        assert_eq!(names, want);
        assert_eq!(names.len(), 4);
        remove(&file_stem("直前の黄色の★4つ以上").unwrap());
        install_samples();
        assert_eq!(list().len(), 3, "消したサンプルは戻さない");
        assert!(is_sample(&file_stem("黄色の★3つ以上").unwrap()));
        assert!(!is_sample("mine"));
        // 名前を変えても、決まったファイルに上書きする
        let mut m = load(&file_stem("黄色の★3つ以上").unwrap()).unwrap();
        m.name = "自分用".into();
        save_as(&m, "mine").unwrap();
        m.name = "自分用2".into();
        save_as(&m, "mine").unwrap();
        assert_eq!(load("mine").unwrap().name, "自分用2");
        assert!(exists("mine") && !exists("nothing"));
        // コピー: サンプルからもでき、2 回目は番号が付く
        let y = file_stem("黄色の★3つ以上").unwrap();
        let c1 = copy(&y).unwrap();
        let c2 = copy(&y).unwrap();
        assert_eq!(load(&c1).unwrap().name, "黄色の★3つ以上のコピー");
        assert_eq!(load(&c2).unwrap().name, "黄色の★3つ以上のコピー2");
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
        let mut a = DayResult { races: 2, line_hits: 1, line_ret: 9.0, box_hits: 1, box_ret: 30.0, p_sum: 0.0, ..Default::default() };
        a.add(&DayResult { races: 2, ..Default::default() });
        assert_eq!(a.races, 4);
        assert!((a.line_roi() - 37.5).abs() < 1e-9);
        assert!((a.box_roi() - 31.25).abs() < 1e-9);
    }

    fn late_values() -> Late {
        Late { done: true, et: [Some(6.80), Some(6.70), Some(6.75), Some(6.90), Some(6.70), Some(6.95)], wind: Some(5.0), wave: Some(8.0), stab: true, changed: false, pred: None, ev: None, seq: 1 }
    }

    #[test]
    fn late_fields_need_the_late_info_and_may_match_before_it() {
        let perms = crate::model::perms();
        let r = race();
        let p = pred(&perms);
        let c = |field, op, value| Cond { field, op, value, or: false, open: 0, close: 0 };
        let m = Macro { name: "x".into(), conds: vec![c(Field::Star, Op::Ge, 4.0), c(Field::Wind, Op::Ge, 5.0), c(Field::Stab, Op::Eq, 1.0)], actions: Actions::default() };
        // 直前情報がないレースは、条件を満たさない。ただし、取りに行く候補にはなる(「満たすかもしれない」)
        let none = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None };
        assert!(!none.matches(&m));
        assert!(none.may_match(&m));
        // 直前情報のない条件が合わなければ、候補にもならない
        let low = Macro { conds: vec![c(Field::Star, Op::Ge, 5.0), c(Field::Wind, Op::Ge, 5.0)], ..m.clone() };
        assert!(!none.may_match(&low));
        // 取ったあとは、ふつうの判定
        let l = late_values();
        let got = RaceView { late: Some(&l), ..RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None } };
        assert!(got.matches(&m));
        let calm = Macro { conds: vec![c(Field::Wind, Op::Le, 3.0)], ..m.clone() };
        assert!(!got.matches(&calm) && !got.may_match(&calm));
        // 展示タイム・順位(同じタイムは同じ順位)
        assert!(got.matches_cond(&c(Field::Exh(1), Op::Le, 6.70)));
        assert!(got.matches_cond(&c(Field::ExhRank(1), Op::Eq, 1.0)) && got.matches_cond(&c(Field::ExhRank(4), Op::Eq, 1.0)));
        assert!(got.matches_cond(&c(Field::ExhRank(5), Op::Eq, 6.0)));
        // 6 艇そろっていなければ順位は分からない
        let mut part = late_values();
        part.et[3] = None;
        let pv = RaceView { late: Some(&part), ..RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None } };
        assert!(!pv.matches_cond(&c(Field::ExhRank(0), Op::Ge, 1.0)));
        assert!(pv.matches_cond(&c(Field::Exh(0), Op::Ge, 6.0)));
        assert!(m.uses_late() && !Macro::default().uses_late());
    }

    #[test]
    fn share_code_carries_the_late_fields_the_two_decimals_and_the_late_notice() {
        let m = Macro {
            name: "直前".into(),
            conds: vec![
                Cond { field: Field::Exh(0), op: Op::Le, value: 6.75, or: false, open: 0, close: 0 },
                Cond { field: Field::Stab, op: Op::Eq, value: 0.0, or: false, open: 0, close: 0 },
                Cond { field: Field::DStar, op: Op::Ge, value: 4.0, or: true, open: 0, close: 0 },
            ],
            actions: Actions { list: true, notify: false, mark: true, tally: false, notify_late: true },
        };
        let back = from_share_code(&share_code(&m)).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.conds[0].value_text(), "6.75");
        // 前の版の保存(notify_late がない)も読める
        let old: Actions = serde_json::from_str(r#"{"list":true,"notify":false,"mark":true,"tally":true}"#).unwrap();
        assert!(!old.notify_late);
    }

    #[test]
    fn pick_fields_count_the_picks_and_the_late_one_needs_the_late_info() {
        let perms = crate::model::perms();
        let r = race();
        let mut p = pred(&perms);
        p.p = vec![0.01; 120];
        let c = |f, op, value| Cond { field: f, op, value, or: false, open: 0, close: 0 };
        let none = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None };
        assert!(none.matches_cond(&c(Field::Picks, Op::Eq, 0.0)));
        assert!(!none.matches_cond(&c(Field::Picks, Op::Ge, 1.0)));
        p.p[0] = 0.20;
        p.p[1] = 0.15;
        p.p[2] = 0.13;
        let some = RaceView { race: &r, pred: Some(&p), grade: "G1", perms: &perms, late: None };
        assert!(some.matches_cond(&c(Field::Picks, Op::Eq, 2.0)), "3 つあっても最大 2 点");
        // 直前の予想の点数は、直前情報がないと分からない
        assert!(!some.matches_cond(&c(Field::DPicks, Op::Ge, 1.0)) && !some.matches_cond(&c(Field::DPicks, Op::Eq, 0.0)));
        assert!(is_late(Field::DPicks) && !is_late(Field::Picks));
    }

    #[test]
    fn the_or_sample_needs_fastest_exhibition_early_race_and_either_special_or_strong_motor() {
        let perms = crate::model::perms();
        let m = samples().into_iter().find(|m| m.name.starts_with("★5黄色含む×展示最速")).expect("サンプル");
        assert!(parens_ok(&m.conds));
        let mut r = race();
        let mut p = pred(&perms);
        p.star = 5;
        let mut late = Late { done: true, et: [Some(6.70), Some(6.72), Some(6.73), Some(6.74), Some(6.75), Some(6.76)], wind: None, wave: None, stab: false, changed: false, pred: Some(p.clone()), ev: None, seq: 1 };
        late.pred.as_mut().unwrap().star = 5;
        let view = |r: &Race, p: &Prediction, l: &Late| RaceView { race: r, pred: Some(p), grade: "G1", perms: &perms, late: Some(l) }.matches(&m);
        // 展示が最速で、5R、予選、モーター 30: 特選でもモーター 40 以上でもないので、外れる
        r.rno = 5;
        r.name = "予選".into();
        r.boats[0].as_mut().unwrap().motor2 = 30.0;
        assert!(!view(&r, &p, &late));
        // モーター 40 以上、または特選のどちらかで、当てはまる
        r.boats[0].as_mut().unwrap().motor2 = 45.0;
        assert!(view(&r, &p, &late));
        r.boats[0].as_mut().unwrap().motor2 = 30.0;
        r.name = "特選".into();
        assert!(view(&r, &p, &late));
        // 10R は、後半なので外れる
        r.rno = 10;
        assert!(!view(&r, &p, &late));
        // 展示が最速でなければ、外れる
        r.rno = 5;
        let mut slow = late.clone();
        slow.et = [Some(6.80), Some(6.72), Some(6.73), Some(6.74), Some(6.75), Some(6.76)];
        assert!(!view(&r, &p, &slow));
    }
}
