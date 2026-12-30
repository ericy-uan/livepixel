//! Around the words: Chinese punctuation, numbers, sums, dates, symbols, English words, double Pinyin and
//! traditional characters.
use windows::{core::w, Win32::{Foundation::SYSTEMTIME, Globalization::*, System::SystemInformation::GetLocalTime}};

/// The Chinese mark for a key. Quotes open here and are closed by [`Quotes`].
pub fn mark(c: char) -> Option<&'static str> {
    Some(match c {
        ',' => "，",
        '.' => "。",
        ';' => "；",
        ':' => "：",
        '?' => "？",
        '!' => "！",
        '\\' | '/' => "、",
        '[' => "【",
        ']' => "】",
        '{' => "「",
        '}' => "」",
        '(' => "（",
        ')' => "）",
        '<' => "《",
        '>' => "》",
        '"' => "“",
        '\'' => "‘",
        '^' => "……",
        '_' => "——",
        '$' | '£' | '¥' => "￥",
        '~' => "～",
        '`' => "·",
        _ => return None,
    })
}
/// Every second quote closes.
#[derive(Default)]
pub struct Quotes {
    double: bool,
    single: bool,
}
impl Quotes {
    pub fn turn(&mut self, m: &'static str) -> &'static str {
        let (open, closed) = match m {
            "“" => (&mut self.double, "”"),
            "‘" => (&mut self.single, "’"),
            _ => return m,
        };
        *open = !*open;
        if *open {
            m
        } else {
            closed
        }
    }
}

const PLAIN: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const FORMAL: [&str; 10] = ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"];
/// 1234 as 一千二百三十四, or in the characters used on cheques.
fn counted(n: u64, formal: bool) -> String {
    let (digits, places) = if formal { (FORMAL, ["", "拾", "佰", "仟"]) } else { (PLAIN, ["", "十", "百", "千"]) };
    if n == 0 {
        return digits[0].into();
    }
    let mut out = String::new();
    let mut gap = false;
    for (group, name) in [(3, if formal { "万亿" } else { "万亿" }), (2, "亿"), (1, "万"), (0, "")] {
        let part = n / 10_000u64.pow(group) % 10_000;
        if part == 0 {
            gap = !out.is_empty();
            continue;
        }
        for p in (0..4).rev() {
            let d = part / 10u64.pow(p) % 10;
            if d == 0 {
                gap |= !out.is_empty();
                continue;
            }
            if std::mem::take(&mut gap) {
                out.push('零')
            }
            // 十二, not 一十二.
            if !(d == 1 && p == 1 && out.is_empty() && !formal) {
                out += digits[d as usize]
            }
            out += places[p as usize]
        }
        gap = false;
        out += name
    }
    out
}
fn one_by_one(s: &str, zero: &str) -> String {
    s.chars().map(|c| match c.to_digit(10) {
        Some(0) => zero.to_string(),
        Some(d) => PLAIN[d as usize].to_string(),
        None => c.to_string(),
    }).collect()
}
/// + − × ÷ ^ % and brackets.
struct Sum<'a>(std::iter::Peekable<std::str::Chars<'a>>);
impl Sum<'_> {
    fn value(s: &str) -> Option<f64> {
        let mut sum = Sum(s.chars().peekable());
        let v = sum.add(0)?;
        (sum.0.next().is_none() && v.is_finite()).then_some(v)
    }
    fn add(&mut self, deep: u8) -> Option<f64> {
        let mut v = self.times(deep)?;
        while let Some(c) = self.0.next_if(|c| matches!(c, '+' | '-')) {
            let b = self.times(deep)?;
            v = if c == '+' { v + b } else { v - b }
        }
        Some(v)
    }
    fn times(&mut self, deep: u8) -> Option<f64> {
        let mut v = self.power(deep)?;
        while let Some(c) = self.0.next_if(|c| matches!(c, '*' | '/')) {
            let b = self.power(deep)?;
            v = if c == '*' { v * b } else { v / b }
        }
        Some(v)
    }
    fn power(&mut self, deep: u8) -> Option<f64> {
        let v = self.one(deep)?;
        match self.0.next_if_eq(&'^') {
            Some(_) if deep < 40 => Some(v.powf(self.power(deep + 1)?)),
            Some(_) => None,
            None => Some(v),
        }
    }
    fn one(&mut self, deep: u8) -> Option<f64> {
        if deep > 40 {
            return None;
        }
        if self.0.next_if_eq(&'-').is_some() {
            return Some(-self.one(deep + 1)?);
        }
        let mut v = if self.0.next_if_eq(&'(').is_some() {
            let v = self.add(deep + 1)?;
            self.0.next_if_eq(&')')?;
            v
        } else {
            let mut s = String::new();
            while let Some(c) = self.0.next_if(|c| c.is_ascii_digit() || *c == '.') {
                s.push(c)
            }
            s.parse().ok()?
        };
        while self.0.next_if_eq(&'%').is_some() {
            v /= 100.
        }
        Some(v)
    }
}
fn number(v: f64) -> String {
    let s = format!("{v:.8}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}
/// What the letters after v stand for: 123, 12.5, 2026-12-30 or 3*(4+5).
pub fn numbers(s: &str) -> Vec<String> {
    let s = s.trim_end_matches('=');
    let mut out = vec![];
    let parts: Vec<&str> = s.split(['.', '-', '/']).collect();
    if let [y, m, d] = parts[..] {
        if let (4, Ok(m @ 1..=12), Ok(d @ 1..=31)) = (y.len(), m.parse::<u64>(), d.parse::<u64>()) {
            if y.bytes().all(|b| b.is_ascii_digit()) {
                out.push(format!("{y}年{m}月{d}日"));
                out.push(format!("{}年{}月{}日", one_by_one(y, "〇"), counted(m, false), counted(d, false)));
                out.push(format!("{y}-{m:02}-{d:02}"))
            }
        }
    }
    let plain = !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.matches('.').count() < 2;
    if plain {
        let (whole, rest) = s.split_once('.').unwrap_or((s, ""));
        if let Ok(n) = whole.parse::<u64>().map_err(|_| ()).and_then(|n| if n < 10u64.pow(16) { Ok(n) } else { Err(()) }) {
            let tail = if rest.is_empty() { String::new() } else { format!("点{}", one_by_one(rest, "零")) };
            out.push(counted(n, false) + &tail);
            let mut money = counted(n, true) + "元";
            let coin = |i: usize| rest.as_bytes().get(i).map_or(0, |b| (b - b'0') as usize);
            if coin(0) + coin(1) == 0 {
                money += "整"
            } else {
                if coin(0) > 0 {
                    money += &format!("{}角", FORMAL[coin(0)])
                } else {
                    money.push('零')
                }
                if coin(1) > 0 {
                    money += &format!("{}分", FORMAL[coin(1)])
                }
            }
            if rest.len() < 3 {
                out.push(money)
            }
            if rest.is_empty() {
                out.push(counted(n, true));
            }
        }
        if rest.is_empty() {
            out.push(one_by_one(s, "〇"))
        }
    } else if let Some(v) = Sum::value(s) {
        out.push(number(v));
        out.push(format!("{s}={}", number(v)))
    }
    out.dedup();
    out
}
/// Dates and times for the usual short forms.
pub fn now(letters: &str) -> Vec<String> {
    moment(letters, &unsafe { GetLocalTime() })
}
fn moment(letters: &str, t: &SYSTEMTIME) -> Vec<String> {
    let (y, m, d) = (t.wYear, t.wMonth as u64, t.wDay as u64);
    match letters {
        "rq" | "riqi" => vec![
            format!("{y}年{m}月{d}日"),
            format!("{y}-{m:02}-{d:02}"),
            format!("{}年{}月{}日", one_by_one(&y.to_string(), "〇"), counted(m, false), counted(d, false)),
        ],
        "sj" | "shijian" => vec![
            format!("{:02}:{:02}", t.wHour, t.wMinute),
            format!("{y}年{m}月{d}日 {:02}:{:02}", t.wHour, t.wMinute),
        ],
        "xq" | "xingqi" => vec![format!("星期{}", ["日", "一", "二", "三", "四", "五", "六"][t.wDayOfWeek as usize % 7])],
        _ => vec![],
    }
}
const SIGNS: &str = "开心😊|高兴😊|哈哈😄|哈哈哈😂|笑😄|笑死😂|大笑😆|微笑🙂|偷笑🤭|哭😭|大哭😭|难过😢|伤心😢|流泪😢|生气😠|愤怒😡|惊讶😮|害怕😨|害羞😊|尴尬😅|无语😑|晕😵|困😪|睡觉😴|晚安🌙|早安🌞|再见👋|你好👋|谢谢🙏|拜托🙏|加油💪|厉害👍|赞👍|好的👌|没问题👌|鼓掌👏|握手🤝|胜利✌️|爱❤️|爱心❤️|心❤️|喜欢😍|我爱你❤️|亲亲😘|抱抱🤗|心碎💔|玫瑰🌹|花🌸|鲜花💐|礼物🎁|生日快乐🎂|蛋糕🎂|干杯🍻|啤酒🍺|咖啡☕|茶🍵|吃饭🍚|米饭🍚|面条🍜|火锅🍲|苹果🍎|西瓜🍉|香蕉🍌|葡萄🍇|草莓🍓|汉堡🍔|披萨🍕|冰淇淋🍦|太阳☀️|月亮🌙|星星⭐|下雨🌧️|雨🌧️|雪❄️|下雪❄️|雪人⛄|闪电⚡|火🔥|彩虹🌈|地球🌍|猫🐱|狗🐶|猪🐷|熊猫🐼|老虎🐯|兔子🐰|猴子🐵|鸡🐔|牛🐮|马🐴|龙🐲|鱼🐟|鸟🐦|汽车🚗|飞机✈️|火车🚄|地铁🚇|自行车🚲|船🚢|火箭🚀|房子🏠|学校🏫|医院🏥|手机📱|电脑💻|电话📞|相机📷|电影🎬|音乐🎵|唱歌🎤|游戏🎮|足球⚽|篮球🏀|书📖|钱💰|红包🧧|鞭炮🧨|烟花🎆|恭喜🎉|庆祝🎉|新年快乐🎉|圣诞节🎄|圣诞树🎄|闹钟⏰|时间⏰|邮件📧|问题❓|疑问❓|注意⚠️|警告⚠️|禁止🚫|思考🤔|酷😎|口罩😷|感冒🤧|生病🤒|吐🤮|机器人🤖|鬼👻|天使😇|宝宝👶|老师👩‍🏫|警察👮|医生👨‍⚕️|中国🇨🇳|对√✓|正确✓✔|错×✗|错误✗❌|箭头→←↑↓|左←|右→|上↑|下↓|五角星★☆|三角形△▲|圆○●◎|圆圈○●|正方形□■|菱形◇◆|省略号……|破折号——|书名号《》|人民币￥|美元$|欧元€|英镑£|日元￥|度℃°|摄氏度℃|华氏度℉|加号+＋|减号-－|乘×|乘号×|除÷|除号÷|等于=≈|约等于≈|不等于≠|大于等于≥|小于等于≤|正负±|无穷∞|根号√|平方²|立方³|平方米㎡|派π|圆周率π|阿尔法α|贝塔β|伽马γ|德尔塔δΔ|欧米伽ωΩ|西格玛σΣ|版权©|商标™®|分数½¼¾|序号①②③④⑤|罗马数字ⅠⅡⅢⅣⅤ|音符♪♫|男♂|女♀|点·|空格　";
/// Pictures and symbols for a Chinese word.
pub fn signs(word: &str) -> Vec<String> {
    for entry in SIGNS.split('|') {
        let Some(rest) = entry.strip_prefix(word) else { continue };
        if rest.is_empty() || rest.chars().any(|c| matches!(c as u32, 0x4e00..=0x9fff)) {
            continue;
        }
        // One picture may take several characters. Plain symbols are one each.
        if word == "省略号" || word == "破折号" || rest.chars().any(|c| c as u32 >= 0x1f000 || c == '\u{fe0f}') {
            return vec![rest.into()];
        }
        return rest.chars().map(String::from).collect();
    }
    vec![]
}
const ENGLISH: &str = "about account admin again agent amazon android answer apple apps awesome backup beautiful because before best bluetooth browser bug business button bye calendar call camera chat chatgpt check chrome claude click close cloud code codex coffee computer config copy cool data deadline debug default delete demo design desktop dev discord docker docs done download draft edit email emoji enter error every excel exit export face facebook feedback file finish first folder free friday friend game github gmail good google great group happy hello help here home host html http https icon idea image import info input install instagram internet invite iphone java javascript job json keyboard kpi laptop later link linux list livepixel login logo love mac mail manager markdown maybe meeting memory menu message microsoft model monday money monitor morning mouse movie music name netflix network never new nice night note notion number nvidia office offer okay online open opencapture order page party password paypal pdf phone photo photoshop plan please plus powerpoint ppt price print problem product profile project prompt python question quick radio ready really release remote reply report reset review router rust safe sale saturday save screen script search send server service setting settings share shop show shutdown size skype slack smart software sorry sound speed spotify sql start status steam stop store story studio style sunday super support sure sync system table task taskbar teams telegram test text thank thanks thing think thursday time today token tomorrow tool trello tuesday twitter ubuntu ui update upload url usb user valorant version video vip visa voice vpn wait web website wechat wednesday week weekend welcome whatsapp wifi windows word work world wow yahoo yes yesterday youtube zoom";
/// English words that begin like this, the exact one first.
pub fn english(letters: &str) -> Vec<&'static str> {
    if letters.len() < 3 {
        return vec![];
    }
    let mut found: Vec<&str> = ENGLISH.split(' ').filter(|w| w.starts_with(letters)).collect();
    found.sort_by_key(|w| w.len());
    found.truncate(if found.first() == Some(&letters) { 1 } else { 2 });
    found
}
/// Simplified to traditional characters, as Windows knows them.
pub fn traditional(s: &str) -> String {
    let source: Vec<u16> = s.encode_utf16().collect();
    let mut out = vec![0u16; source.len() * 2 + 2];
    let n = unsafe { LCMapStringEx(w!("zh-CN"), LCMAP_TRADITIONAL_CHINESE, &source, Some(&mut out), None, None, windows::Win32::Foundation::LPARAM(0)) };
    if n <= 0 {
        return s.into();
    }
    String::from_utf16_lossy(&out[..n as usize])
}
/// Two keys for every syllable. The order: the setting, then the finals of q w e r t y u i o p a s d f g h j k l z x c v b n m ;
const DOUBLE: [(&str, bool, &str); 4] = [
    ("xiaohe", false, "iu ei e uan ue,ve un u i uo,o ie a ong,iong ai en eng ang an ing,uai iang,uang ou ia,ua ao ui,v in iao ian -"),
    ("ziranma", false, "iu ia,ua e uan ue,ve ing,uai u i uo,o un a ong,iong iang,uang en eng ang an ao ai ei ie iao ui,v ou in ian -"),
    ("microsoft", true, "iu ia,ua e uan,er ue,ve uai,v u i uo,o un a ong,iong iang,uang en eng ang an ao ai ei ie iao ui,ve ou in ian ing"),
    ("sogou", true, "iu ia,ua e uan,er ue,ve uai,v u i uo,o un a ong,iong iang,uang en eng ang an ao ai ei ie iao ui ou in ian ing"),
];
const KEYS: &str = "qwertyuiopasdfghjklzxcvbnm;";
/// The scheme uses the key ; for a syllable.
pub fn semicolon(scheme: &str) -> bool {
    DOUBLE.iter().any(|d| d.0 == scheme && d.1)
}
/// The keys of double Pinyin written out, with ' between the syllables.
pub fn written(scheme: &str, keys: &str, valid: impl Fn(&str) -> bool) -> Option<String> {
    let (_, through_o, table) = DOUBLE.iter().find(|d| d.0 == scheme)?;
    let finals = |k: char| -> Vec<&str> {
        KEYS.find(k).and_then(|i| table.split(' ').nth(i)).map_or(vec![], |f| f.split(',').collect())
    };
    let keys: Vec<char> = keys.chars().filter(|c| *c != '\'').collect();
    let mut out: Vec<String> = vec![];
    for pair in keys.chunks(2) {
        let first = match pair[0] {
            'v' => "zh".into(),
            'i' => "ch".into(),
            'u' => "sh".into(),
            c => c.to_string(),
        };
        let Some(&second) = pair.get(1) else {
            out.push(first);
            break;
        };
        let joined: String = pair.iter().collect();
        let found = if matches!(pair[0], 'a' | 'e' | 'o') {
            if *through_o && pair[0] == 'o' {
                finals(second).into_iter().find(|f| valid(f)).map(String::from)
            } else if pair[0] == second {
                Some(first.clone())
            } else if valid(&joined) {
                Some(joined.clone())
            } else {
                finals(second).into_iter().find(|f| f.starts_with(pair[0]) && valid(f)).map(String::from)
            }
        } else {
            finals(second).into_iter().map(|f| format!("{first}{f}")).find(|s| valid(s))
        };
        out.push(found.unwrap_or(joined))
    }
    Some(out.join("'"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn punctuation_and_quotes() {
        assert_eq!(mark(','), Some("，"));
        assert_eq!(mark('?'), Some("？"));
        assert_eq!(mark('^'), Some("……"));
        assert_eq!(mark('@'), None);
        let mut q = Quotes::default();
        assert_eq!([q.turn("“"), q.turn("‘"), q.turn("’"), q.turn("‘"), q.turn("”"), q.turn("“"), q.turn("，")], ["“", "‘", "’", "’", "”", "”", "，"]);
    }
    #[test]
    fn numbers_in_words() {
        for (n, s) in [(0, "零"), (10, "十"), (12, "十二"), (105, "一百零五"), (110, "一百一十"), (2026, "二千零二十六"), (10_001, "一万零一"), (100_500, "十万零五百"), (12_000_000, "一千二百万"), (100_000_001, "一亿零一")] {
            assert_eq!(counted(n, false), s)
        }
        assert_eq!(numbers("123")[..3], ["一百二十三", "壹佰贰拾叁元整", "壹佰贰拾叁"]);
        assert_eq!(numbers("12.5")[..2], ["十二点五", "壹拾贰元伍角"]);
        assert_eq!(numbers("0.05")[1], "零元零伍分");
        assert!(numbers("2026").contains(&"二〇二六".to_string()));
        assert!(numbers("").is_empty() && numbers("99999999999999999999").len() == 1);
    }
    #[test]
    fn sums_and_dates() {
        assert_eq!(numbers("3*(4+5)="), ["27", "3*(4+5)=27"]);
        assert_eq!(numbers("0.1+0.2")[0], "0.3");
        assert_eq!(numbers("2^10")[0], "1024");
        assert_eq!(numbers("200*15%")[0], "30");
        assert!(numbers("1/0").is_empty() && numbers("1+").is_empty() && numbers(&"(".repeat(500)).is_empty());
        assert_eq!(numbers("2026-12-30")[..2], ["2026年12月30日", "二〇二六年十二月三十日"]);
        let t = SYSTEMTIME { wYear: 2026, wMonth: 12, wDay: 30, wDayOfWeek: 3, wHour: 9, wMinute: 5, ..Default::default() };
        assert_eq!(moment("rq", &t)[0], "2026年12月30日");
        assert_eq!(moment("sj", &t)[0], "09:05");
        assert_eq!(moment("xq", &t), ["星期三"]);
    }
    #[test]
    fn symbols_words_and_traditional() {
        assert_eq!(signs("开心"), ["😊"]);
        assert_eq!(signs("五角星"), ["★", "☆"]);
        assert_eq!(signs("爱"), ["❤️"]);
        assert!(signs("哈").is_empty());
        assert_eq!(english("hel"), ["help", "hello"]);
        assert_eq!(english("hello"), ["hello"]);
        assert_eq!(traditional("学习汉语"), "學習漢語");
    }
    #[test]
    fn two_keys_for_a_syllable() {
        let d = crate::ime::tests::dict();
        let w = |scheme: &str, keys: &str| written(scheme, keys, |s| d.id(s).is_some()).unwrap();
        assert_eq!(w("xiaohe", "nihc"), "ni'hao");
        assert_eq!(w("xiaohe", "vsgo"), "zhong'guo");
        assert_eq!(w("xiaohe", "ahaiuuv"), "ang'ai'shu'zh");
        assert_eq!(w("ziranma", "nihk"), "ni'hao");
        assert_eq!(w("microsoft", "ojx;"), "an'xing");
        assert_eq!(w("sogou", "ulpy"), "shai'puai".replace("puai", "py"));
        assert_eq!(w("sogou", "lvpn"), "lui".replace("lui", "lv") + "'pin");
        assert!(written("", "ni", |_| true).is_none());
        assert!(semicolon("microsoft") && !semicolon("xiaohe"));
        for s in DOUBLE {
            assert_eq!(s.2.split(' ').count(), KEYS.len())
        }
    }
}
