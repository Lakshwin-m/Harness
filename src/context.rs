use crate::provider::ChatMessage;

/// Conservative provider-independent token estimate (roughly four bytes/token).
pub fn estimate_tokens(messages: &[ChatMessage]) -> usize {
    messages
        .iter()
        .map(|message| {
            let content = message.content.as_deref().unwrap_or_default().len();
            let calls = message
                .tool_calls
                .as_ref()
                .map(|calls| {
                    calls
                        .iter()
                        .map(|call| call.function.arguments.len() + call.function.name.len())
                        .sum()
                })
                .unwrap_or(0);
            (content + calls).div_ceil(4) + 4
        })
        .sum()
}

/// Preserve the system message and newest messages, replacing omitted history with
/// an explicit note so the model knows that context was compacted.
pub fn fit_messages(messages: &[ChatMessage], budget: usize) -> Vec<ChatMessage> {
    if messages.is_empty() || estimate_tokens(messages) <= budget {
        return messages.to_vec();
    }
    let system = messages.first().filter(|m| m.role == "system").cloned();
    let start = usize::from(system.is_some());
    let mut kept = Vec::new();
    let mut used = system
        .as_ref()
        .map(|m| estimate_tokens(std::slice::from_ref(m)))
        .unwrap_or(0);
    for message in messages[start..].iter().rev() {
        let cost = estimate_tokens(std::slice::from_ref(message));
        if used + cost > budget && !kept.is_empty() {
            break;
        }
        used += cost;
        kept.push(message.clone());
    }
    kept.reverse();
    let dropped = messages.len().saturating_sub(start + kept.len());
    let mut output = Vec::new();
    if let Some(system) = system {
        output.push(system);
    }
    if dropped > 0 {
        let summary = messages[start..start + dropped]
            .iter()
            .filter_map(|message| message.content.as_deref())
            .map(|text| {
                text.chars()
                    .take(120)
                    .collect::<String>()
                    .replace('\n', " ")
            })
            .collect::<Vec<_>>()
            .join(" | ");
        output.push(ChatMessage::system(format!(
            "[Context summary: {dropped} older messages were compacted. Earlier text: {summary}]"
        )));
    }
    output.extend(kept);
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_latest_history_and_marks_compaction() {
        let messages = vec![
            ChatMessage::system("rules"),
            ChatMessage::user("old ".repeat(500)),
            ChatMessage::user("latest"),
        ];
        let fitted = fit_messages(&messages, 100);
        assert_eq!(fitted.first().unwrap().role, "system");
        assert!(
            fitted
                .iter()
                .any(|m| m.content.as_deref() == Some("latest"))
        );
        assert!(fitted.iter().any(|m| {
            m.content
                .as_deref()
                .unwrap_or_default()
                .contains("Context summary")
        }));
    }
}
