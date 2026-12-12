//! Offline Mandarin search keys for one display name. The caller strips the
//! extension for files only. The source path is never changed or normalized.
use pinyin::ToPinyin;

fn han(ch: char) -> bool {
    matches!(ch, '〇' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')
}

// Only override ambiguous readings. Inspect adjacent characters in the
// original text so punctuation and digits are real word boundaries. The
// default for everything else comes from the crate's full character table.
fn reading(left: char, ch: char, right: char, default: &'static str) -> &'static str {
    match (left, ch, right) {
        (
            _,
            '重',
            '庆' | '慶' | '复' | '複' | '新' | '叠' | '疊' | '阳' | '陽' | '逢' | '生' | '来'
            | '來',
        )
        | (
            _,
            '重',
            '启' | '啟' | '试' | '試' | '置' | '命' | '构' | '構' | '建' | '做' | '组' | '組',
        )
        | (
            _,
            '重',
            '播' | '放' | '印' | '写' | '寫' | '修' | '装' | '裝' | '发' | '發' | '定' | '排'
            | '开' | '開',
        )
        | ('去' | '多' | '双' | '雙' | '三', '重', _) => "chong",
        // 排行榜 and 安排行程 need different readings of the same pair.
        ('排', '行', '程' | '李' | '走' | '动' | '動' | '驶' | '駛') => "xing",
        (
            '银' | '銀' | '商' | '央' | '分' | '总' | '總' | '农' | '農' | '建' | '交' | '工'
            | '排' | '换' | '換' | '每' | '内' | '內' | '外',
            '行',
            _,
        )
        | (
            _,
            '行',
            '业' | '業' | '情' | '列' | '号' | '號' | '距' | '首' | '尾' | '规' | '規' | '家'
            | '长' | '長',
        ) => "hang",
        (
            '音' | '声' | '聲' | '器' | '民' | '弦' | '管' | '军' | '軍' | '配' | '交' | '奏',
            '乐' | '樂',
            _,
        )
        | (
            _,
            '乐' | '樂',
            '器' | '队' | '隊' | '团' | '團' | '曲' | '谱' | '譜' | '章' | '理' | '坛' | '壇'
            | '手',
        ) => "yue",
        (
            '成' | '增' | '生' | '校' | '家' | '队' | '隊' | '组' | '組' | '部' | '院' | '厅'
            | '廳' | '局',
            '长' | '長',
            _,
        ) => "zhang",
        (
            _,
            '长' | '長',
            '安' | '沙' | '城' | '江' | '春' | '治' | '白' | '兴' | '興' | '乐' | '樂' | '寿'
            | '壽' | '征' | '隆',
        )
        | (
            _,
            '长' | '長',
            '度' | '宽' | '寬' | '期' | '途' | '短' | '久' | '假' | '篇' | '效' | '时' | '時'
            | '跑' | '三' | '按',
        )
        | (
            _,
            '长' | '長',
            '文' | '图' | '圖' | '视' | '視' | '片' | '线' | '線' | '链' | '鏈' | '截',
        )
        | ('时' | '時' | '延' | '超' | '全' | '特' | '漫' | '擅' | '拉', '长' | '長', _) => {
            "chang"
        }
        ('成' | '京' | '首' | '魔', '都', _) | (_, '都', '市' | '会' | '會' | '江' | '城') => {
            "du"
        }
        (_, '厦' | '廈', '门' | '門') => "xia",
        ('西', '藏', _) | (_, '藏', '族' | '语' | '語' | '文') => "zang",
        (_, '会' | '會', '计' | '計') => "kuai",
        (_, '校', '对' | '對' | '准' | '準' | '验' | '驗' | '正' | '稿') => "jiao",
        (_, '角', '色' | '逐') | ('主' | '配', '角', _) => "jue",
        ('出', '差', _) | (_, '差', '旅' | '事') => "chai",
        ('密', '钥' | '鑰', _) => "yue",
        (
            _,
            '调' | '調',
            '试' | '試' | '整' | '节' | '節' | '优' | '優' | '色' | '音' | '和' | '解',
        ) => "tiao",
        (_, '弹' | '彈', '窗' | '出' | '奏' | '琴' | '唱' | '性' | '跳') => "tan",
        (_, '还' | '還', '款' | '贷' | '貸' | '原' | '书' | '書' | '债' | '債' | '钱' | '錢')
        | ('归' | '歸' | '偿' | '償' | '返', '还' | '還', _) => "huan",
        (_, '传' | '傳', '记' | '記') | ('自' | '外' | '列' | '浒' | '滸', '传' | '傳', _) => {
            "zhuan"
        }
        (_, '便', '宜') => "pian",
        (_, '朝', '霞' | '夕' | '气' | '氣') => "zhao",
        _ => default,
    }
}

/// Return compact ASCII full spelling and initials, keeping literal letters
/// and numbers in both. A name without a recognized Han reading has no keys.
pub(super) fn keys(name: &str) -> Option<(String, String)> {
    if name.is_ascii() || !name.chars().any(han) {
        return None;
    }
    let mut full = String::with_capacity(name.len() + name.len() / 2);
    let mut initials = String::with_capacity(name.len());
    let mut has_reading = false;
    let mut chars = name.chars().peekable();
    let mut left = '\0';
    while let Some(ch) = chars.next() {
        if han(ch)
            && let Some(py) = ch.to_pinyin()
        {
            let syllable = reading(
                left,
                ch,
                chars.peek().copied().unwrap_or_default(),
                py.plain(),
            );
            let start = full.len();
            for letter in syllable.chars() {
                match letter {
                    'a'..='z' => full.push(letter.to_ascii_uppercase()),
                    'ü' => full.push('V'),
                    'ê' => full.push('E'),
                    _ => {}
                }
            }
            if let Some(&initial) = full.as_bytes().get(start) {
                has_reading = true;
                initials.push(initial as char);
            }
        } else {
            let literal = match ch {
                'Ａ'..='Ｚ' | 'ａ'..='ｚ' | '０'..='９' => (ch as u32 - 0xfee0) as u8 as char,
                _ => ch,
            };
            if literal.is_ascii_alphanumeric() {
                full.push(literal.to_ascii_uppercase());
                initials.push(literal.to_ascii_uppercase());
            }
        }
        left = ch;
    }
    has_reading.then_some((full, initials))
}

#[cfg(test)]
mod tests {
    use super::keys;

    fn check(name: &str, full: &str, initials: &str) {
        let actual = keys(name).unwrap();
        assert_eq!(actual.0, full, "{name}");
        assert_eq!(actual.1, initials, "{name}");
    }

    #[test]
    fn no_redundant_keys_for_non_han_names() {
        for name in [
            "",
            "A1.txt",
            "Café 2026",
            "ＣＳＶ",
            "データ-123",
            "🌿📜",
            "Русский",
        ] {
            assert_eq!(keys(name), None, "{name}");
        }
    }

    #[test]
    fn ordinary_and_mixed_names() {
        check("项目计划", "XIANGMUJIHUA", "XMJH");
        check(
            "FileSkiff-项目 2026_v2",
            "FILESKIFFXIANGMU2026V2",
            "FILESKIFFXM2026V2",
        );
        check("ＡＩ 资料 ０２", "AIZILIAO02", "AIZL02");
        check("女儿·旅行·绿色", "NVERLVXINGLVSE", "NELXLS");
        check("工作.資料夾", "GONGZUOZILIAOJIA", "GZZLJ");
        check("二〇二六", "ERLINGERLIU", "ELEL");
    }

    #[test]
    fn different_readings_in_one_name() {
        check("重庆银行行程", "CHONGQINGYINHANGXINGCHENG", "CQYHXC");
        check("重慶銀行行程", "CHONGQINGYINHANGXINGCHENG", "CQYHXC");
        check("音乐与快乐", "YINYUEYUKUAILE", "YYYKL");
        check("音樂與快樂", "YINYUEYUKUAILE", "YYYKL");
        check("长安校长", "CHANGANXIAOZHANG", "CAXZ");
        check("長安成長", "CHANGANCHENGZHANG", "CACZ");
        check("重试重量", "CHONGSHIZHONGLIANG", "CSZL");
        check("会计会议", "KUAIJIHUIYI", "KJHY");
        check("成都厦门", "CHENGDUXIAMEN", "CDXM");
        check("行程银行", "XINGCHENGYINHANG", "XCYH");
        check("安排行程", "ANPAIXINGCHENG", "APXC");
        check("排行榜", "PAIHANGBANG", "PHB");
        check("银行程序", "YINHANGCHENGXU", "YHCX");
        check("出差还款", "CHUCHAIHUANKUAN", "CCHK");
        check("西藏旅行", "XIZANGLVXING", "XZLX");
        check("调研调试", "DIAOYANTIAOSHI", "DYTS");
        check("长沙市长", "CHANGSHASHIZHANG", "CSSZ");
    }

    #[test]
    fn separators_do_not_create_context() {
        check("银-行程", "YINXINGCHENG", "YXC");
        check("重_庆", "ZHONGQING", "ZQ");
        check("新年快乐.mp3", "XINNIANKUAILEMP3", "XNKLMP3");
    }
}
