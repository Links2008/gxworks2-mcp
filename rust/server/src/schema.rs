use serde_json::Value;

#[derive(Debug)]
pub struct ArgumentError {
    pub field: String,
    pub expected: String,
}

fn error(field: &str, expected: impl Into<String>) -> ArgumentError {
    ArgumentError {
        field: if field.is_empty() { "arguments" } else { field }.into(),
        expected: expected.into(),
    }
}

fn property_path(field: &str, key: &str) -> String {
    if field.is_empty() {
        key.into()
    } else {
        format!("{field}.{key}")
    }
}

fn value_type(kind: &str, value: &Value) -> (bool, &'static str) {
    match kind {
        "null" => (value.is_null(), "空值"),
        "string" => (value.is_string(), "字符串"),
        "boolean" => (value.is_boolean(), "布尔值"),
        "integer" => (value.is_i64() || value.is_u64(), "整数"),
        "number" => (value.is_number(), "数字"),
        "array" => (value.is_array(), "列表"),
        "object" => (value.is_object(), "对象"),
        _ => (false, "已声明的参数类型"),
    }
}

/// Validate the vocabulary declared by the MCP contracts and return the first useful field error.
pub fn check(rule: &Value, value: &Value, field: &str) -> Result<(), ArgumentError> {
    if !rule.is_object() {
        return Ok(());
    }
    if let Some(kind) = rule["type"].as_str() {
        let (matches, expected) = value_type(kind, value);
        if !matches {
            return Err(error(field, format!("需要{expected}")));
        }
    } else if let Some(kinds) = rule["type"].as_array() {
        let types: Vec<_> = kinds
            .iter()
            .filter_map(Value::as_str)
            .map(|kind| value_type(kind, value))
            .collect();
        if !types.iter().any(|(matches, _)| *matches) {
            let expected = types
                .iter()
                .map(|(_, label)| *label)
                .collect::<Vec<_>>()
                .join("或");
            return Err(error(field, format!("需要{expected}")));
        }
    }
    if let Some(options) = rule["oneOf"].as_array() {
        if options
            .iter()
            .filter(|option| check(option, value, field).is_ok())
            .take(2)
            .count()
            != 1
        {
            return Err(error(field, "必须恰好匹配一种参数格式"));
        }
    }
    if let Some(text) = value.as_str() {
        let count = text.chars().count() as u64;
        if let Some(min) = rule["minLength"].as_u64().filter(|n| count < *n) {
            return Err(error(field, format!("至少 {min} 个字符")));
        }
        if let Some(max) = rule["maxLength"].as_u64().filter(|n| count > *n) {
            return Err(error(field, format!("最多 {max} 个字符")));
        }
    }
    if let Some(options) = rule["anyOf"].as_array() {
        let mut failures = Vec::with_capacity(options.len());
        for option in options {
            match check(option, value, field) {
                Ok(()) => break,
                Err(err) => failures.push(err),
            }
        }
        if failures.len() == options.len() {
            let deepest = failures.into_iter().max_by_key(|issue| issue.field.len());
            return Err(deepest.unwrap_or_else(|| error(field, "没有可用的参数格式")));
        }
    }
    if let Some(options) = rule["enum"].as_array() {
        if !options.contains(value) {
            let choices = options
                .iter()
                .map(|choice| {
                    choice
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| choice.to_string())
                })
                .collect::<Vec<_>>()
                .join("、");
            return Err(error(field, format!("可用值为 {choices}")));
        }
    }
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = rule["minimum"].as_f64() {
            if number < minimum {
                return Err(error(field, format!("最小值为 {minimum}")));
            }
        }
        if let Some(maximum) = rule["maximum"].as_f64() {
            if number > maximum {
                return Err(error(field, format!("最大值为 {maximum}")));
            }
        }
    }
    if let (Some(text), Some(pattern)) = (value.as_str(), rule["pattern"].as_str()) {
        if !regex::Regex::new(pattern).is_ok_and(|re| re.is_match(text)) {
            return Err(error(field, format!("需符合约定格式 {pattern}")));
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(minimum) = rule["minItems"]
            .as_u64()
            .filter(|&n| n > items.len() as u64)
        {
            return Err(error(field, format!("至少 {minimum} 项")));
        }
        if let Some(maximum) = rule["maxItems"]
            .as_u64()
            .filter(|&n| n < items.len() as u64)
        {
            return Err(error(field, format!("最多 {maximum} 项")));
        }
        for (index, item) in items.iter().enumerate() {
            check(&rule["items"], item, &format!("{field}[{index}]"))?;
        }
    }
    if let Some(object) = value.as_object() {
        let count = object.len() as u64;
        if let Some(min) = rule["minProperties"].as_u64().filter(|n| count < *n) {
            return Err(error(field, format!("至少 {min} 个属性")));
        }
        if let Some(max) = rule["maxProperties"].as_u64().filter(|n| count > *n) {
            return Err(error(field, format!("最多 {max} 个属性")));
        }
        if let Some(required) = rule["required"].as_array() {
            for key in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(key) {
                    return Err(error(&property_path(field, key), "必须提供"));
                }
            }
        }
        for (key, item) in object {
            let path = property_path(field, key);
            match rule["properties"].get(key) {
                Some(property) => check(property, item, &path)?,
                None if rule["additionalProperties"] == false => {
                    return Err(error(&path, "请使用此工具列出的字段"));
                }
                None => check(&rule["additionalProperties"], item, &path)?,
            }
        }
    }
    Ok(())
}

#[test]
fn exclusive_forms_and_unicode_bounds() {
    use serde_json::json;
    let rule = json!({"oneOf":[{"required":["il"]},{"required":["rungs"]}],
        "properties":{"il":{"minLength":1,"maxLength":2}}});
    assert!(check(&rule, &json!({"il":"汉字"}), "action_edit").is_ok());
    for v in [
        json!({}),
        json!({"il":""}),
        json!({"il":"三字长"}),
        json!({"il":"LD","rungs":[]}),
    ] {
        assert!(check(&rule, &v, "action_edit").is_err());
    }
    let rule = json!({"minProperties":1,"maxProperties":1,"additionalProperties":{"maxLength":2}});
    for v in [json!({}), json!({"x":"a","y":"b"}), json!({"x":"abc"})] {
        assert!(check(&rule, &v, "device_comments").is_err());
    }
}
