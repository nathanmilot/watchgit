#[cfg(test)]
mod tests {
    use crate::ansi::{strip_ansi, ansi_to_spans};
    use crate::git::extract_hash;
    use crate::graph::{is_simple_connector, is_empty_jj, transform_graph};

    #[test]
    fn test_strip_ansi_basic() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m"), "red");
    }

    #[test]
    fn test_strip_ansi_no_codes() {
        assert_eq!(strip_ansi("plain text"), "plain text");
    }

    #[test]
    fn test_strip_ansi_empty() {
        assert_eq!(strip_ansi(""), "");
    }

    #[test]
    fn test_extract_hash_short_sha() {
        let line = "* abcdef1234567 commit message";
        assert_eq!(extract_hash(line), Some("abcdef1234567".to_string()));
    }

    #[test]
    fn test_extract_hash_ansi_colored() {
        let line = "\x1b[33m* abcdef1234567\x1b[0m commit";
        assert_eq!(extract_hash(line), Some("abcdef1234567".to_string()));
    }

    #[test]
    fn test_extract_hash_no_hash() {
        assert_eq!(extract_hash("| |   no hash here"), None);
    }

    #[test]
    fn test_extract_hash_too_short() {
        assert_eq!(extract_hash("* abcdef commit"), None);
    }

    #[test]
    fn test_is_simple_connector_junction() {
        assert!(is_simple_connector("|\\    "));
        assert!(is_simple_connector("|/    "));
    }

    #[test]
    fn test_is_simple_connector_not_junction() {
        assert!(!is_simple_connector("| |   "));
        assert!(!is_simple_connector("|     "));
    }

    #[test]
    fn test_is_simple_connector_has_hash() {
        // Lines with hashes are never simple connectors
        assert!(!is_simple_connector("|\\ abcdef1 commit"));
    }

    #[test]
    fn test_is_empty_jj_hash_only() {
        assert!(is_empty_jj("* abcdef1234567"));
    }

    #[test]
    fn test_is_empty_jj_with_message() {
        assert!(!is_empty_jj("* abcdef1234567 commit message"));
    }

    #[test]
    fn test_transform_graph_merge_commit() {
        let result = transform_graph("*   merge commit", None, None);
        assert!(result.contains('\u{25cf}')); // ●
        assert!(result.contains('\u{2510}')); // ┐
    }

    #[test]
    fn test_transform_graph_fork() {
        let prev = Some("|\\    ".to_string());
        let prev_str: Option<&str> = prev.as_deref();
        let result = transform_graph("* normal commit", prev_str, None);
        assert!(result.contains('\u{25cf}')); // ●
        assert!(result.contains('\u{2510}')); // ┐
    }

    #[test]
    fn test_transform_graph_join() {
        let next = Some("|/    ".to_string());
        let next_str: Option<&str> = next.as_deref();
        let result = transform_graph("* normal commit", None, next_str);
        assert!(result.contains('\u{25cf}')); // ●
        assert!(result.contains('\u{2518}')); // ┘
    }

    #[test]
    fn test_ansi_to_spans_bold_red() {
        let input = "\x1b[1;31mbold red\x1b[0m";
        let spans = ansi_to_spans(input);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content, "bold red");
    }

    #[test]
    fn test_ansi_to_spans_multiple_spans() {
        let input = "\x1b[31mred\x1b[0m normal \x1b[32mgreen\x1b[0m";
        let spans = ansi_to_spans(input);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].content, "red");
        assert_eq!(spans[1].content, " normal ");
        assert_eq!(spans[2].content, "green");
    }
}
