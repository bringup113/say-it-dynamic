//! 只处理整句中文指令，无法确定含义时交回正常听写。
mod formula;

use num::{BigInt, BigRational, Signed, Zero};

pub(crate) fn expand(input: &str, disabled: &[String]) -> Option<String> {
    expand_command(sentence(&normalize(input)), disabled, false)
}

pub(crate) fn expand_selection(
    selected: &str,
    spoken: &str,
    disabled: &[String],
) -> Option<String> {
    let spoken = normalize(spoken);
    let command = request_body(sentence(&spoken));
    let only_phrases = [
        "只要结果",
        "只要答案",
        "只给我结果",
        "只告诉我结果",
        "只输出结果",
        "只显示结果",
        "只保留结果",
        "不要公式",
    ];
    let only = strip_suffix(command, &only_phrases).or_else(|| {
        only_phrases
            .iter()
            .find_map(|word| command.strip_prefix(word))
            .map(|s| s.trim_start_matches([',', ' ']))
    });
    let command = request_body(only.unwrap_or(command).trim());
    let command = strip_subject(command)
        .trim_end_matches(['呢', '啊', '呀'])
        .trim_end();
    let calculation = [
        "计算一下",
        "计算出",
        "计算",
        "算一下",
        "算一算",
        "算出来",
        "算出",
        "算算",
        "算",
    ]
    .iter()
    .find_map(|prefix| command.strip_prefix(prefix));
    let body = strip_subject(
        calculation
            .unwrap_or(command)
            .trim_start_matches([',', ' ']),
    );
    let selected = match selection_operand(selected, disabled)? {
        Selection::Formula(result) => {
            match body {
                "" if calculation.is_some() || only.is_some() => {}
                "等于多少" | "是多少" | "等于几" | "得多少" | "得几" | "多少" | "结果"
                | "结果是多少" | "结果等于多少" | "答案是多少" | "等于" | "=" => {
                }
                _ => return None,
            }
            let output = display(&result);
            if only.is_some() {
                return Some(output);
            }
            let relation = if is_terminating(&result) { "=" } else { "≈" };
            let expr = selected
                .trim()
                .strip_suffix(['=', '＝'])
                .unwrap_or(selected.trim());
            return Some(format!("{expr}{relation}{output}"));
        }
        Selection::Value(value) => value,
    };
    let command = selection_command(body)?;
    // 保留分隔空格，避免把选中的 13 和口述的 700 当作 13700。
    expand_command(&format!("{selected} {command}"), disabled, only.is_some())
}

fn strip_subject(command: &str) -> &str {
    [
        "这个公式",
        "这个算式",
        "这道题",
        "这个数字",
        "这个金额",
        "这个日期",
        "这个数",
        "这个",
    ]
    .iter()
    .find_map(|prefix| command.strip_prefix(prefix))
    .unwrap_or(command)
    .trim_start()
}

const QUESTIONS: &[&str] = &["等于多少", "是多少", "等于几", "等于", "="];

fn selection_command(command: &str) -> Option<String> {
    if command.is_empty() {
        return None;
    }
    if let Some(places) = command
        .strip_prefix("小数点后保留")
        .or_else(|| command.strip_prefix("保留小数点后"))
        .and_then(|s| s.strip_suffix('位'))
    {
        return Some(format!("保留{places}位小数"));
    }
    let rate = strip_suffix(command, QUESTIONS).unwrap_or(command);
    if rate.starts_with("百分之") || rate.strip_suffix('%').and_then(number).is_some() {
        return Some(format!("的{command}"));
    }
    for (from, to) in [
        ("乘一下", "乘以"),
        ("加一下", "加"),
        ("减一下", "减"),
        ("除一下", "除以"),
        ("打个", "打"),
        ("打一个", "打"),
        ("相当于多少", "等于多少"),
        ("是多少", "等于多少"),
        ("有多少", "等于多少"),
        ("变成", "转成"),
        ("改为", "转成"),
        ("改成", "转成"),
        ("换为", "转成"),
    ] {
        if let Some(rest) = command.strip_prefix(from) {
            return Some(format!("{to}{rest}"));
        }
    }
    Some(
        match command {
            "大写" | "大写金额" | "用大写表示" => "转为金额大写",
            "用中文数字表示" | "中文数字" => "转中文数字",
            "用阿拉伯数字表示" | "阿拉伯数字" => "转阿拉伯数字",
            "加个千分位" | "加上千分位" | "加上千分位分隔符" => "加千分位",
            "用英文日期表示" | "英文日期" => "转英文日期",
            "英文简写" | "英文缩写" => "转英文缩写",
            "中文日期" => "转中文日期",
            _ => command,
        }
        .to_owned(),
    )
}

pub(crate) enum Selection {
    Value(String),
    Formula(BigRational),
}

pub(crate) fn selection_operand(selected: &str, disabled: &[String]) -> Option<Selection> {
    let selected = normalize(selected.trim());
    // 数值与完整算式分开处理，避免把选区末尾的运算符和口述片段拼成指令。
    let enabled = |key: &str| !disabled.iter().any(|k| k == key);
    let amount = selected.strip_prefix("人民币").unwrap_or(&selected).trim();
    let amount = amount.strip_suffix('元').unwrap_or(amount);
    let numeric = ["arithmetic", "percent", "money", "chinese", "format"]
        .iter()
        .any(|key| enabled(key))
        && number(amount).is_some();
    let date = convert_date(&selected, "数字日期").is_some();
    let units = enabled("units")
        && UNITS
            .iter()
            .flat_map(|group| group.iter())
            .any(|(unit, _)| selected.strip_suffix(unit).and_then(number).is_some());
    if date {
        return enabled("date").then_some(Selection::Value(selected));
    }
    if numeric || units {
        return Some(Selection::Value(selected));
    }
    if !enabled("arithmetic") || (selected.contains('%') && !enabled("percent")) {
        return None;
    }
    formula::evaluate(&selected).map(Selection::Formula)
}

fn normalize(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap(),
            '负' => '-',
            _ => c,
        })
        .collect()
}

fn sentence(input: &str) -> &str {
    input.trim().trim_end_matches(['。', '!', '?', '.']).trim()
}

fn expand_command(text: &str, disabled: &[String], result_only: bool) -> Option<String> {
    let enabled = |key: &str| !disabled.iter().any(|k| k == key);
    if let Some((value, target)) = conversion_request(text) {
        if enabled("money")
            && matches!(
                target,
                "大写" | "金额大写" | "大写金额" | "人民币大写" | "中文大写"
            )
        {
            let amount = value.strip_prefix("人民币").unwrap_or(value).trim();
            return money(&number(amount.strip_suffix('元').unwrap_or(amount))?);
        }
        if enabled("date") {
            if let Some(date) = convert_date(value, target) {
                return Some(date);
            }
        }
        if enabled("chinese") && matches!(target, "中文数字" | "中文") {
            let value = number(value)?;
            let unsigned = value.trim_start_matches('-');
            let (whole, frac) = unsigned.split_once('.').unwrap_or((unsigned, ""));
            let mut out = chinese_integer(whole, &LOWER, ["", "十", "百", "千"])?;
            if out.starts_with("一十") {
                out.remove(0);
            }
            if !frac.is_empty() {
                out.push('点');
                out.extend(frac.bytes().map(|b| LOWER[(b - b'0') as usize]));
            }
            if value.starts_with('-') {
                out.insert(0, '负');
            }
            return Some(out);
        }
        if enabled("chinese") && matches!(target, "阿拉伯数字" | "数字") {
            return number(value);
        }
    }
    if enabled("format") {
        if let Some(value) = strip_suffix(text, &["增加千分位", "加千分位", "添加千分位"])
        {
            let value = number(value)?;
            let (whole, frac) = value.split_at(value.find('.').unwrap_or(value.len()));
            let digits = whole.trim_start_matches('-');
            let mut result = String::from(if whole.starts_with('-') { "-" } else { "" });
            for (i, d) in digits.chars().enumerate() {
                if i > 0 && (digits.len() - i) % 3 == 0 {
                    result.push(',');
                }
                result.push(d);
            }
            result.push_str(frac);
            return Some(result);
        }
        if let Some((value, places)) = text
            .strip_suffix("位小数")
            .and_then(|s| s.split_once("保留"))
        {
            let places: usize = number(places)?.parse().ok()?;
            if places > 12 {
                return None;
            }
            return Some(format_decimal(&decimal(value)?, places, true));
        }
    }
    let asked = strip_suffix(text, QUESTIONS);
    let expr = asked.unwrap_or(text);
    if enabled("units") {
        if let Some(result) = convert_units(expr) {
            return Some(result);
        }
    }
    if enabled("percent") {
        if let Some(result) = percentage(expr, result_only) {
            return Some(result);
        }
    }
    if enabled("arithmetic") {
        return arithmetic(expr, asked.is_some(), result_only);
    }
    None
}

fn decimal(s: &str) -> Option<BigRational> {
    let value = number(s)?;
    // 听写结束时同步计算，对单个操作数限制精度，避免超长数字占用主流程。
    if value.len() > 256 {
        return None;
    }
    let scale = value.split_once('.').map_or(0, |(_, f)| f.len());
    Some(BigRational::new(
        value.replace('.', "").parse().ok()?,
        BigInt::from(10).pow(scale as u32),
    ))
}

// 只在输出时四舍五入，避免二进制浮点误差。
fn format_decimal(value: &BigRational, places: usize, fixed: bool) -> String {
    let scaled = value * BigInt::from(10).pow(places as u32);
    let rounded = scaled.round().to_integer();
    let mut text = format!("{:0width$}", rounded.abs(), width = places + 1);
    if places > 0 {
        text.insert(text.len() - places, '.');
        if !fixed {
            text = text.trim_end_matches('0').trim_end_matches('.').to_string();
        }
    }
    if rounded.is_negative() {
        text.insert(0, '-');
    }
    text
}

fn is_terminating(n: &BigRational) -> bool {
    // 有限小数的分母只含 2 和 5，所需小数位不会超过分母的二进制位数。
    let bound = n.denom().bits() as u32;
    (BigInt::from(10).pow(bound) % n.denom()).is_zero()
}

fn display(n: &BigRational) -> String {
    let places = if is_terminating(n) {
        n.denom().bits() as usize
    } else {
        12
    };
    format_decimal(n, places, false)
}

// 同组统一换算到毫米、平方毫米、毫克或毫升。长单位在前，避免把千米拆成千和米。
const UNITS: &[&[(&str, i64)]] = &[
    &[
        ("千米", 1_000_000),
        ("公里", 1_000_000),
        ("分米", 100),
        ("厘米", 10),
        ("毫米", 1),
        ("米", 1000),
    ],
    &[
        ("平方千米", 1_000_000_000_000),
        ("平方公里", 1_000_000_000_000),
        ("公顷", 10_000_000_000),
        ("平方米", 1_000_000),
        ("平方分米", 10_000),
        ("平方厘米", 100),
        ("平方毫米", 1),
    ],
    &[
        ("吨", 1_000_000_000),
        ("千克", 1_000_000),
        ("公斤", 1_000_000),
        ("斤", 500_000),
        ("毫克", 1),
        ("克", 1000),
    ],
    &[
        ("立方米", 1_000_000),
        ("立方分米", 1000),
        ("立方厘米", 1),
        ("毫升", 1),
        ("升", 1000),
    ],
];

fn convert_units(expr: &str) -> Option<String> {
    let (from, to) = [
        "换算成",
        "换算为",
        "转换成",
        "转换为",
        "转为",
        "转成",
        "转",
        "换成",
        "等于多少",
    ]
    .iter()
    .find_map(|word| expr.split_once(word))?;
    let to = to.trim();
    for group in UNITS {
        if let Some((_, divisor)) = group.iter().find(|(name, _)| *name == to) {
            // “千”既可能是数位，也可能属于单位。两种读法数值不一致时保留原文。
            let mut candidates = group.iter().filter_map(|(name, factor)| {
                Some(decimal(from.trim().strip_suffix(name)?)? * BigInt::from(*factor))
            });
            let first = candidates.next()?;
            if candidates.any(|other| other != first) {
                return None;
            }
            let value = first / BigInt::from(*divisor);
            return Some(format!("{}{to}", display(&value)));
        }
    }
    None
}

fn percentage(expr: &str, result_only: bool) -> Option<String> {
    let (base, rate) =
        if let Some((base, discount)) = expr.strip_suffix('折').and_then(|s| s.split_once('打')) {
            let mut rate = decimal(discount)?;
            if rate.is_negative() {
                return None;
            }
            if rate <= BigRational::from_integer(10.into()) {
                rate *= BigInt::from(10);
            } else if discount.contains(['十', '点', '.'])
                || rate >= BigRational::from_integer(100.into())
            {
                return None;
            }
            (base, rate)
        } else {
            let (base, pct) = ["的", "乘以", "乘", "×", "*"]
                .iter()
                .find_map(|sep| expr.split_once(sep))?;
            let pct = pct.trim();
            (
                base,
                decimal(
                    pct.strip_prefix("百分之")
                        .or_else(|| pct.strip_suffix('%'))?,
                )?,
            )
        };
    let base = base.trim().strip_suffix('元').unwrap_or(base);
    let result = decimal(base)? * &rate / BigInt::from(100);
    if result_only {
        return Some(display(&result));
    }
    Some(format!(
        "{} × {}% = {}",
        number(base)?,
        display(&rate),
        display(&result)
    ))
}

fn arithmetic(expr: &str, asked: bool, result_only: bool) -> Option<String> {
    for (word, symbol) in [
        ("加上", "+"),
        ("加", "+"),
        ("+", "+"),
        ("减去", "−"),
        ("减", "−"),
        ("乘以", "×"),
        ("乘", "×"),
        ("×", "×"),
        ("*", "×"),
        ("除以", "÷"),
        ("除", "÷"),
        ("÷", "÷"),
        ("−", "−"),
        ("-", "−"),
        ("/", "÷"),
    ] {
        // 裸连字符和斜杠也用于日期、编号、分数。
        if matches!(word, "-" | "/") && !asked && !expr.contains(&format!(" {word} ")) {
            continue;
        }
        let unsigned = expr.strip_prefix(['-', '−']).unwrap_or(expr);
        let Some((_, right)) = unsigned.split_once(word) else {
            continue;
        };
        let left = &expr[..expr.len() - right.len() - word.len()];
        let (a, b) = (decimal(left)?, decimal(right)?);
        let result = match symbol {
            "+" => &a + &b,
            "−" => &a - &b,
            "×" => &a * &b,
            _ if !b.is_zero() => &a / &b,
            _ => return None,
        };
        let output = display(&result);
        if result_only {
            return Some(output);
        }
        let relation = if is_terminating(&result) { "=" } else { "≈" };
        return Some(format!(
            "{} {symbol} {} {relation} {output}",
            number(left)?,
            number(right)?
        ));
    }
    None
}

// 只在指令开头接收请求语，在转换动词的位置容忍“转位”。不从聊天正文提取子串。
fn request_body(mut text: &str) -> &str {
    for prefixes in [
        &["麻烦你", "麻烦", "请你", "请"][..],
        &["帮我", "帮忙", "给我"],
        &["把", "将"],
    ] {
        if let Some(rest) = prefixes.iter().find_map(|word| text.strip_prefix(word)) {
            text = rest.trim_start();
        }
    }
    text.strip_suffix('吧').unwrap_or(text).trim_end()
}

fn conversion_request(text: &str) -> Option<(&str, &str)> {
    let text = request_body(text);
    let (value, target) = [
        "转换为",
        "转换成",
        "转换位",
        "转换",
        "转为",
        "转位",
        "转成",
        "换成",
        "改成",
        "写成",
        "转",
    ]
    .iter()
    .find_map(|verb| text.split_once(verb))
    .or_else(|| text.strip_suffix("金额大写").map(|s| (s, "金额大写")))?;
    let value = value.trim_end();
    Some((
        value.strip_suffix(',').unwrap_or(value).trim(),
        target.trim(),
    ))
}

fn convert_date(raw: &str, target: &str) -> Option<String> {
    let target = target.strip_suffix("格式").unwrap_or(target).trim_end();
    let (year, month, day) = if let Some((year, rest)) = raw.split_once('年') {
        let (month, day) = rest.split_once('月')?;
        (
            number(year)?,
            number(month)?,
            number(day.trim().strip_suffix(['日', '号'])?)?,
        )
    } else {
        let sep = if raw.contains('/') { '/' } else { '-' };
        let (year, rest) = raw.trim().split_once(sep)?;
        let (month, day) = rest.split_once(sep)?;
        if ![year, month, day]
            .iter()
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        (year.to_string(), month.to_string(), day.to_string())
    };
    if year.len() != 4 {
        return None;
    }
    let month: u8 = month.parse().ok()?;
    let day: u8 = day.parse().ok()?;
    let year: i32 = year.parse().ok()?;
    if year <= 0 {
        return None;
    }
    let date = time::Date::from_calendar_date(year, month.try_into().ok()?, day).ok()?;
    Some(match target {
        "数字日期" => date.to_string(),
        "中文日期" => format!("{year}年{month}月{day}日"),
        "英文" | "英文日期" | "英文全称" => format!("{} {day}, {year}", date.month()),
        "英文缩写" | "英文日期缩写" | "英文简写" => {
            format!("{:.3} {day}, {year}", date.month())
        }
        _ => return None,
    })
}

fn strip_suffix<'a>(s: &'a str, endings: &[&str]) -> Option<&'a str> {
    endings.iter().find_map(|end| s.strip_suffix(end)).map(|s| {
        let s = s.trim_end();
        s.strip_suffix(',').unwrap_or(s).trim()
    })
}

const LOWER: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

fn number(raw: &str) -> Option<String> {
    let s = raw.trim();
    let unsigned = s.strip_prefix(['-', '−']).unwrap_or(s);
    let (unsigned, shift) = match unsigned.chars().last()? {
        unit @ ('万' | '亿')
            if unsigned.contains(['.', '点'])
                || unsigned.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            (
                unsigned.strip_suffix(unit)?,
                if unit == '万' { 4 } else { 8 },
            )
        }
        _ => (unsigned, 0),
    };
    let (whole, fraction) = unsigned.split_once(['.', '点']).unwrap_or((unsigned, ""));
    let mut fraction: String = fraction
        .chars()
        .map(|c| match c {
            '0'..='9' => Some(c),
            '〇' => Some('0'),
            _ => char::from_digit(LOWER.iter().position(|d| *d == c)? as u32, 10),
        })
        .collect::<Option<_>>()?;
    let whole = if whole.is_ascii() {
        whole.to_owned()
    } else {
        let mut place = 10_000;
        for c in whole.chars() {
            match c {
                '万' | '亿' => place = 10_000,
                '千' | '百' | '十' => {
                    let next = match c {
                        '千' => 1000,
                        '百' => 100,
                        _ => 10,
                    };
                    if next >= place {
                        return None;
                    }
                    place = next;
                }
                _ => {}
            }
        }
        crate::providers::local_asr::itn::parse_cn_integer(&whole.chars().collect::<Vec<_>>())?
            .to_string()
    };
    if whole.is_empty() || (unsigned.contains(['.', '点']) && fraction.is_empty()) {
        return None;
    }
    if whole.contains(',') {
        let mut groups = whole.split(',');
        if !(1..=3).contains(&groups.next()?.len()) || !groups.all(|g| g.len() == 3) {
            return None;
        }
    }
    let mut digits = whole.replace(',', "");
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if shift > 0 {
        while fraction.len() < shift {
            fraction.push('0');
        }
        digits.push_str(&fraction[..shift]);
        fraction.drain(..shift);
    }
    let digits = digits.trim_start_matches('0');
    let mut result = if digits.is_empty() {
        "0".to_string()
    } else {
        digits.to_string()
    };
    if !fraction.is_empty() {
        result.push('.');
        result.push_str(&fraction);
    }
    if s.starts_with(['-', '−']) && result.bytes().any(|b| matches!(b, b'1'..=b'9')) {
        result.insert(0, '-');
    }
    Some(result)
}

const UPPER: [char; 10] = ['零', '壹', '贰', '叁', '肆', '伍', '陆', '柒', '捌', '玖'];

fn chinese_integer(s: &str, digits: &[char; 10], places: [&str; 4]) -> Option<String> {
    if s == "0" {
        return Some("零".into());
    }
    let groups = ["", "万", "亿", "万亿"];
    if s.len() > 4 * groups.len() {
        return None;
    }
    let mut out = String::new();
    let mut zero = false;
    for (index, chunk) in s.as_bytes().rchunks(4).enumerate().rev() {
        let mut nonzero = false;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'0' {
                zero = !out.is_empty();
                continue;
            }
            if zero {
                out.push('零');
                zero = false;
            }
            nonzero = true;
            out.push(digits[(b - b'0') as usize]);
            out.push_str(places[chunk.len() - i - 1]);
        }
        if nonzero {
            out.push_str(groups[index]);
        }
    }
    Some(out)
}

fn money(value: &str) -> Option<String> {
    if value.starts_with('-') {
        return None;
    }
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let cents = fraction.trim_end_matches('0');
    if cents.len() > 2 {
        return None;
    }
    let mut out = chinese_integer(whole, &UPPER, ["", "拾", "佰", "仟"])?;
    out.push('元');
    if cents.is_empty() {
        out.push('整');
    }
    for (i, b) in cents.bytes().enumerate() {
        if b == b'0' {
            if whole != "0" {
                out.push('零');
            }
        } else {
            out.push(UPPER[(b - b'0') as usize]);
            out.push(['角', '分'][i]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_formulas_keep_the_original_expression() {
        for (expr, command, expected) in [
            ("1+1", "等于多少？", "1+1=2"),
            ("1+1", "计算结果", "1+1=2"),
            ("100*85%", "算一下", "100*85%=85"),
            ("100+200-50", "帮我计算", "100+200-50=250"),
            ("(100+200)*2", "结果是多少", "(100+200)*2=600"),
            ("1+1", "只要结果", "2"),
            ("1+1", "算一下这个公式", "1+1=2"),
            ("２ ＋ 3 × 4 =", "请帮我算一下吧。", "２ ＋ 3 × 4 =14"),
            ("-0.1+0.2", "算一算", "-0.1+0.2=0.1"),
            ("1/3", "得多少", "1/3≈0.333333333333"),
            ("8/2/2", "算一下，只告诉我结果", "2"),
        ] {
            assert_eq!(
                expand_selection(expr, command, &[]).as_deref(),
                Some(expected),
                "{expr} / {command}"
            );
        }
    }

    #[test]
    fn selection_respects_intent_and_categories() {
        for (selected, spoken, category, expected) in [
            (
                "13700",
                "麻烦帮我乘一下二",
                "arithmetic",
                "13700 × 2 = 27400",
            ),
            ("100", "算一下20%是多少", "percent", "100 × 20% = 20"),
            ("12元", "改成大写金额", "money", "壹拾贰元整"),
            ("100", "乘以85%", "percent", "100 × 85% = 85"),
            ("100", "帮我打个八五折吧", "percent", "100 × 85% = 85"),
            ("100", "算一下百分之二十是多少", "percent", "100 × 20% = 20"),
            ("12元", "帮我改成人民币大写", "money", "壹拾贰元整"),
            ("一百零二", "换成阿拉伯数字吧", "chinese", "102"),
            ("1.27米", "相当于多少毫米", "units", "1270毫米"),
            ("12.348", "小数点后保留两位", "format", "12.35"),
            (
                "2024-02-29",
                "把这个日期改成英文简写",
                "date",
                "Feb 29, 2024",
            ),
            ("1+1", "算一下", "arithmetic", "1+1=2"),
            ("100*85%", "算一下", "percent", "100*85%=85"),
        ] {
            assert_eq!(
                expand_selection(selected, spoken, &[]).as_deref(),
                Some(expected),
                "{selected} / {spoken}"
            );
            assert_eq!(expand_selection(selected, spoken, &[category.into()]), None);
        }
        for (expr, command) in [
            ("1+1", "计算并解释过程"),
            ("1+1", "乘以二"),
            ("10+", "2"),
            ("订单1+1", "计算结果"),
            ("1/0", "算一下"),
            ("(1+2", "算一下"),
            ("2024-02-29", "算一下"),
            ("1 2+3", "算一下"),
            ("1+1=3", "等于多少"),
        ] {
            assert_eq!(
                expand_selection(expr, command, &[]),
                None,
                "{expr} / {command}"
            );
        }
    }

    #[test]
    fn recognizes_spoken_amount_requests_only_as_complete_commands() {
        for input in [
            "17200转为大写",
            "把17200转换为大写",
            "请帮我把 17,200 元，转换成金额大写。",
            "麻烦将一万七千二百转成大写",
            "帮我把17200转位大写吧",
        ] {
            assert_eq!(
                expand(input, &[]).as_deref(),
                Some("壹万柒仟贰佰元整"),
                "{input}"
            );
        }
        assert_eq!(expand("把17200转换为大写", &["money".into()]), None);
        for input in [
            "他说把17200转换为大写",
            "把17200转换为大写发给我",
            "不要把17200转成大写",
        ] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn formats_english_dates_from_spoken_requests() {
        for (input, expected) in [
            ("2012年12月1日转位英文", "December 1, 2012"),
            ("2012年12月1日转位英文缩写", "Dec 1, 2012"),
            (
                "请把二零一二年十二月一号转换为英文日期。",
                "December 1, 2012",
            ),
            (
                "帮我把 2024 年 2 月 29 日，转成英文日期缩写",
                "Feb 29, 2024",
            ),
            ("2025-09-09转为英文缩写格式", "Sep 9, 2025"),
            ("2026/05/13换成英文", "May 13, 2026"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(expected), "{input}");
        }
        assert_eq!(expand("2012年12月1日转位英文", &["date".into()]), None);
        for input in [
            "2012年12月1日转为英文怎么说",
            "请把这句话转为英文",
            "2023年2月29日转为英文",
            "17200转位英文",
        ] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn renders_rmb_with_jiao_fen_and_group_zeros() {
        for (input, output) in [
            ("13700转为大写", "壹万叁仟柒佰元整"),
            ("13,700.56金额大写。", "壹万叁仟柒佰元伍角陆分"),
            ("100010001.05元转大写", "壹亿零壹万零壹元零伍分"),
            ("0.50转为大写", "零元伍角"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in [
            "这批货13700元",
            "请把13700转为大写给我",
            "1,2转大写",
            "1.234转大写",
        ] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn converts_spoken_and_written_numbers() {
        for (input, output) in [
            ("一万三千七百点五六转为大写", "壹万叁仟柒佰元伍角陆分"),
            ("１.３７万转为大写", "壹万叁仟柒佰元整"),
            ("13700转中文数字", "一万三千七百"),
            ("负十二点零五转阿拉伯数字", "-12.05"),
            ("一百零二转数字", "102"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in ["一百元买了东西转大写", "十百转数字"] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn computes_exact_decimal_arithmetic() {
        for (input, output) in [
            ("100乘以100", "100 × 100 = 10000"),
            ("０．１ 加 ０．２。", "0.1 + 0.2 = 0.3"),
            ("3−2", "3 − 2 = 1"),
            ("-3 - 2", "-3 − 2 = -5"),
            ("负三减去二", "-3 − 2 = -5"),
            ("一除以八等于多少？", "1 ÷ 8 = 0.125"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in ["2除以零", "1+2+3", "12-15", "100乘100的面积", "2026/12/15"] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn formats_thousands_and_exact_rounding() {
        for (input, output) in [
            ("13700加千分位", "13,700"),
            ("-1234.50增加千分位", "-1,234.50"),
            ("13700保留两位小数", "13700.00"),
            ("9.995保留2位小数", "10.00"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in ["13700保留99999位小数", "我想让13700加千分位"] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn discount_and_percent_are_unambiguous() {
        for (input, output) in [
            ("5000打八五折", "5000 × 85% = 4250"),
            ("5000打8.5折", "5000 × 85% = 4250"),
            ("5000的百分之十五", "5000 × 15% = 750"),
            ("5000乘以15%", "5000 × 15% = 750"),
            ("一百打八折", "100 × 80% = 80"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in ["这件衣服打八折", "500打十一折", "500打八折卖了"] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn converts_only_compatible_units() {
        for (input, output) in [
            ("1.27米转毫米", "1270毫米"),
            ("500平方米转平方厘米", "5000000平方厘米"),
            ("两公斤换算成克", "2000克"),
            ("3.5升转为毫升", "3500毫升"),
            ("一千米转米", "1000米"),
            ("1千米转米", "1000米"),
            ("0.1公顷转平方米", "1000平方米"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in [
            "1米转千克",
            "1米转千米很方便",
            "买了2升转毫升",
            "123转米",
            "1斤转升",
            "一万两千米转公里",
            "一万两千克转公斤",
        ] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn validates_calendar_before_reformatting() {
        for (input, output) in [
            ("2026年12月15日转数字日期格式", "2026-12-15"),
            ("二零二四年二月二十九号转数字日期", "2024-02-29"),
            ("2026-01-09转中文日期", "2026年1月9日"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in [
            "2026年2月29日转数字日期",
            "明天转数字日期",
            "2026年13月1日转数字日期",
            "2026年12月15日",
        ] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }

    #[test]
    fn keeps_small_conversions_and_structural_boundaries() {
        for (input, output) in [
            ("0.0000001毫米转千米", "0.0000000000001千米"),
            ("1除以3", "1 ÷ 3 ≈ 0.333333333333"),
            ("13700，转为大写。", "壹万叁仟柒佰元整"),
            ("13700 转为大写。", "壹万叁仟柒佰元整"),
        ] {
            assert_eq!(expand(input, &[]).as_deref(), Some(output), "{input}");
        }
        for input in [
            "1加2。3加4",
            "100乘以一百再打八折",
            "2026-12-15",
            "零除以零",
            "一百二百转大写",
            "00123-456789",
            "1,00转大写",
        ] {
            assert_eq!(expand(input, &[]), None, "{input}");
        }
    }
}
