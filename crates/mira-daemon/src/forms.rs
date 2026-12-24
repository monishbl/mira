//! Forms an agent or its MCP servers show the user (MCP elicitation's
//! "requestedSchema": flat fields), as the questions Mira's card shows, and
//! the card's answers back as the form's content.

use serde_json::{Map, Value, json};

/// The choices of a field: (value to send, label, description).
fn choices(f: &Value) -> Vec<(Value, String)> {
    let items = if f["type"] == "array" { &f["items"] } else { f };
    if let Some(e) = items["enum"].as_array() {
        let names = items["enumNames"].as_array();
        return e
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let own = v.as_str().map_or_else(|| v.to_string(), str::to_string);
                (v.clone(), names.and_then(|n| n.get(i)).and_then(Value::as_str).map_or(own, str::to_string))
            })
            .collect();
    }
    if let Some(a) = items["oneOf"].as_array().or(items["anyOf"].as_array()) {
        return a
            .iter()
            .filter(|o| !o["const"].is_null())
            .map(|o| {
                let v = &o["const"];
                let own = v.as_str().map_or_else(|| v.to_string(), str::to_string);
                (v.clone(), o["title"].as_str().map_or(own, str::to_string))
            })
            .collect();
    }
    if f["type"] == "boolean" {
        return vec![(json!(true), "Yes".into()), (json!(false), "No".into())];
    }
    Vec::new()
}

/// Each field's name with the question it becomes (all different).
fn fields<'a>(message: &str, schema: &'a Value) -> Vec<(&'a String, &'a Value, String)> {
    let Some(props) = schema["properties"].as_object() else { return Vec::new() };
    let mut out: Vec<(&String, &Value, String)> = Vec::new();
    for (k, f) in props {
        let title = f["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(k);
        let mut q = if props.len() == 1 && !message.trim().is_empty() { message.trim().to_string() } else { title.to_string() };
        if let Some(d) = f["description"].as_str().filter(|d| !d.trim().is_empty() && *d != q) {
            q = format!("{q} ({})", d.trim());
        }
        if out.iter().any(|(_, _, o)| *o == q) {
            q = format!("{q} [{k}]");
        }
        out.push((k, f, q));
    }
    out
}

/// The form as AskUserQuestion's input. None: nothing the card can ask
/// (no fields, or one of a kind it doesn't know).
pub fn questions(message: &str, schema: &Value) -> Option<Value> {
    let fs = fields(message, schema);
    let known = |f: &Value| match f["type"].as_str() {
        Some("string" | "number" | "integer" | "boolean") => true,
        Some("array") => !choices(f).is_empty(),
        _ => false,
    };
    if fs.is_empty() || !fs.iter().all(|(_, f, _)| known(f)) {
        return None;
    }
    let qs: Vec<Value> = fs
        .iter()
        .map(|(k, f, q)| {
            let options: Vec<Value> = choices(f).into_iter().map(|(_, l)| json!({ "label": l, "description": "" })).collect();
            json!({
                "question": q, "header": f["title"].as_str().unwrap_or(k),
                "multiSelect": f["type"] == "array", "options": options,
            })
        })
        .collect();
    Some(json!({ "questions": qs }))
}

/// The labels in a multi-select answer ("Red, Blue"): the known ones, as
/// long as they go (a label may hold a comma), and what's left as typed.
pub fn split_labels(answer: &str, labels: &[String]) -> (Vec<String>, String) {
    let mut by_len: Vec<&String> = labels.iter().filter(|l| !l.is_empty()).collect();
    by_len.sort_by_key(|l| std::cmp::Reverse(l.len()));
    let (mut rest, mut got) = (answer.trim(), Vec::new());
    'next: while !rest.is_empty() {
        for l in &by_len {
            if let Some(r) = rest.strip_prefix(l.as_str())
                && (r.is_empty() || r.starts_with(','))
            {
                got.push((*l).clone());
                rest = r.trim_start_matches(',').trim_start();
                continue 'next;
            }
        }
        break;
    }
    (got, rest.to_string())
}

/// The form's content for these answers (question → answer). None when it
/// doesn't fit the form (a needed field is missing, a number isn't one):
/// then the PC's own form asks.
pub fn content(message: &str, schema: &Value, answers: &[(String, String)]) -> Option<Value> {
    let mut out = Map::new();
    let needed: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    for (k, f, q) in fields(message, schema) {
        let a = answers.iter().find(|(t, _)| *t == q).map(|(_, a)| a.trim()).filter(|a| !a.is_empty());
        let Some(a) = a else {
            if needed.contains(&k.as_str()) {
                return None;
            }
            continue;
        };
        let cs = choices(f);
        let value = |label: &str| cs.iter().find(|(_, l)| l == label).map(|(v, _)| v.clone());
        let v = match f["type"].as_str()? {
            "array" => {
                let labels: Vec<String> = cs.iter().map(|(_, l)| l.clone()).collect();
                let (got, rest) = split_labels(a, &labels);
                if !rest.is_empty() {
                    return None;
                }
                json!(got.iter().filter_map(|l| value(l)).collect::<Vec<_>>())
            }
            "integer" => json!(a.parse::<i64>().ok()?),
            "number" => json!(a.parse::<f64>().ok()?),
            "boolean" => value(a)?,
            _ if cs.is_empty() => json!(a),
            _ => value(a)?,
        };
        out.insert(k.clone(), v);
    }
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_becomes_questions_and_back() {
        let s = json!({ "type": "object", "required": ["env", "n"], "properties": {
            "env": { "type": "string", "title": "Where", "oneOf": [{ "const": "prod", "title": "Live site" }, { "const": "dev", "title": "Test site" }] },
            "n": { "type": "integer", "title": "How many" },
            "tags": { "type": "array", "title": "Tags", "items": { "type": "string", "enum": ["a", "a, b", "c"] } },
            "sure": { "type": "boolean", "title": "Sure" },
            "note": { "type": "string" },
        } });
        let q = questions("Deploy", &s).unwrap();
        let by = |h: &str| q["questions"].as_array().unwrap().iter().find(|x| x["header"] == h).unwrap().clone();
        assert_eq!(by("Where")["options"][0]["label"], "Live site");
        assert_eq!(by("How many")["options"], json!([]));
        assert_eq!(by("Tags")["multiSelect"], true);
        let a = |l: &[(&str, &str)]| l.iter().map(|(q, a)| (q.to_string(), a.to_string())).collect::<Vec<_>>();
        let all = a(&[("Where", "Test site"), ("How many", "3"), ("Tags", "a, b, c"), ("Sure", "No")]);
        assert_eq!(content("Deploy", &s, &all).unwrap(), json!({ "env": "dev", "n": 3, "tags": ["a, b", "c"], "sure": false }));
        // What doesn't fit goes back to the PC's form.
        assert_eq!(content("", &s, &a(&[("Where", "Test site")])), None);
        assert_eq!(content("", &s, &a(&[("Where", "Mars"), ("How many", "3")])), None);
        assert_eq!(content("", &s, &a(&[("Where", "Test site"), ("How many", "many")])), None);
        assert_eq!(questions("x", &json!({ "properties": { "o": { "type": "object" } } })), None);
        assert_eq!(questions("Name?", &json!({ "properties": { "n": { "type": "string" } } })).unwrap()["questions"][0]["question"], "Name?");
    }
}
