//! Quy tắc chấm điểm và kiểm tra dạng dữ liệu của ba loại câu hỏi.
use serde_json::{Value, json};

/// Tỉ lệ điểm của câu đúng/sai theo số ý đúng (thang của đề tốt nghiệp THPT).
const TF_SCALE: [f64; 5] = [0.0, 0.1, 0.25, 0.5, 1.0];

pub fn default_points(kind: &str) -> f64 {
    match kind {
        "mcq" => 0.25,
        "tf" => 1.0,
        _ => 0.5,
    }
}

pub fn parse_number(s: &str) -> Option<f64> {
    let s: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            ',' => '.',
            '−' | '–' => '-',
            c => c,
        })
        .collect();
    if !s.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-')) {
        return None;
    }
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Trả về phần điểm đạt được, từ 0 đến 1.
pub fn grade(kind: &str, answer: &Value, response: &Value) -> f64 {
    match kind {
        "mcq" => f64::from(response.is_u64() && response == answer),
        "tf" => match (answer.as_array(), response.as_array()) {
            (Some(a), Some(r)) if a.len() == 4 && r.len() == 4 => {
                TF_SCALE[a.iter().zip(r).filter(|(a, r)| a == r).count()]
            }
            _ => 0.0,
        },
        "short" => {
            let n = |v: &Value| v.as_str().and_then(parse_number);
            f64::from(matches!((n(answer), n(response)), (Some(a), Some(r)) if (a - r).abs() < 1e-9))
        }
        _ => 0.0,
    }
}

pub fn valid_response(kind: &str, r: &Value) -> bool {
    r.is_null()
        || match kind {
            "mcq" => r.as_u64().is_some_and(|i| i < 4),
            "tf" => r
                .as_array()
                .is_some_and(|a| a.len() == 4 && a.iter().all(|v| v.is_null() || v.is_boolean())),
            _ => r.as_str().is_some_and(|s| s.chars().count() <= 20),
        }
}

pub fn check_question(
    kind: &str,
    level: &str,
    topic: &str,
    stem: &str,
    options: &[String],
    answer: &Value,
) -> Result<(), String> {
    if stem.trim().is_empty() {
        return Err("Chưa có nội dung câu hỏi".into());
    }
    if topic.trim().is_empty() {
        return Err("Chưa chọn chuyên đề".into());
    }
    if !["NB", "TH", "VD", "VDC"].contains(&level) {
        return Err("Mức độ không hợp lệ".into());
    }
    let four = options.len() == 4 && options.iter().all(|o| !o.trim().is_empty());
    match kind {
        "mcq" if !four => Err("Câu trắc nghiệm cần đủ 4 phương án".into()),
        "mcq" if !answer.as_u64().is_some_and(|i| i < 4) => Err("Chưa chọn đáp án đúng".into()),
        "tf" if !four => Err("Câu đúng/sai cần đủ 4 ý".into()),
        "tf" if !answer
            .as_array()
            .is_some_and(|a| a.len() == 4 && a.iter().all(Value::is_boolean)) =>
        {
            Err("Cần chọn đúng hoặc sai cho cả 4 ý".into())
        }
        "short" if !answer.as_str().is_some_and(|s| parse_number(s).is_some()) => {
            Err("Đáp án trả lời ngắn phải là một số, ví dụ 12,5".into())
        }
        "mcq" | "tf" | "short" => Ok(()),
        _ => Err("Loại câu hỏi không hợp lệ".into()),
    }
}

/// `perm[i]` là chỉ số gốc của phương án hiển thị ở vị trí i.
pub fn to_original(kind: &str, perm: &[usize], r: &Value) -> Value {
    match (kind, r.as_u64()) {
        ("mcq", Some(i)) => perm
            .get(i as usize)
            .map_or(Value::Null, |&orig| json!(orig)),
        _ => r.clone(),
    }
}
pub fn to_displayed(kind: &str, perm: &[usize], r: &Value) -> Value {
    match (kind, r.as_u64()) {
        ("mcq", Some(orig)) => perm
            .iter()
            .position(|&o| o as u64 == orig)
            .map_or(Value::Null, |i| json!(i)),
        _ => r.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn true_false_uses_progressive_scale() {
        let a = json!([true, false, true, false]);
        for (r, want) in [
            (json!([false, true, false, true]), 0.0),
            (json!([true, true, false, true]), 0.1),
            (json!([true, false, null, null]), 0.25),
            (json!([true, false, true, true]), 0.5),
            (json!([true, false, true, false]), 1.0),
        ] {
            assert_eq!(grade("tf", &a, &r), want);
        }
    }
    #[test]
    fn short_answer_accepts_vietnamese_decimals() {
        for ok in ["12,5", "12.5", " 12,50 "] {
            assert_eq!(grade("short", &json!("12,5"), &json!(ok)), 1.0);
        }
        assert_eq!(grade("short", &json!("-3"), &json!("−3")), 1.0);
        for wrong in ["", "abc", "inf", "1e1", "12"] {
            assert_eq!(grade("short", &json!("12,5"), &json!(wrong)), 0.0);
        }
    }
    #[test]
    fn missing_answers_score_zero() {
        for (k, a) in [("mcq", json!(0)), ("tf", json!([true, true, true, true])), ("short", json!("0"))] {
            assert_eq!(grade(k, &a, &Value::Null), 0.0);
        }
    }
    #[test]
    fn option_shuffle_round_trips() {
        let perm = [2, 0, 3, 1];
        for i in 0..4 {
            let shown = json!(i);
            assert_eq!(to_displayed("mcq", &perm, &to_original("mcq", &perm, &shown)), shown);
        }
    }
}
