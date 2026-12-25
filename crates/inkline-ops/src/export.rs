//! Markdown export of a book's notes (`inkline notes export`, MCP `book_export_notes`).

use std::collections::HashMap;

use inkline_store::Annotation;

/// The annotations of a book as Markdown: a heading for the book, then the annotations
/// grouped by chapter in reading order, each as a quote block followed by the reader's note.
/// Blocks are separated by one blank line; quoted text and notes are written as they are.
pub(crate) fn annotations_markdown(
    title: &str,
    annotations: &[Annotation],
    chapter_titles: &HashMap<usize, String>,
) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut current_chapter: Option<usize> = None;
    for annotation in annotations {
        if current_chapter != Some(annotation.spine_index) {
            let heading = chapter_titles
                .get(&annotation.spine_index)
                .filter(|chapter_title| !chapter_title.is_empty())
                .map_or_else(
                    || format!("Chapter {}", annotation.spine_index + 1),
                    String::to_owned,
                );
            blocks.push(format!("## {heading}"));
            current_chapter = Some(annotation.spine_index);
        }
        let mut block: Vec<String> = annotation
            .quote_exact
            .lines()
            .map(|line| format!("> {line}"))
            .collect();
        if !annotation.note.is_empty() {
            block.push(String::new());
            block.push(annotation.note.trim_end().to_owned());
        }
        blocks.push(block.join("\n"));
    }
    if blocks.is_empty() {
        return format!("# {title}\n");
    }
    format!("# {title}\n\n{}\n", blocks.join("\n\n"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use inkline_store::HighlightColor;

    use super::*;

    fn annotation(spine_index: usize, start: usize, quote: &str, note: &str) -> Annotation {
        Annotation {
            id: start.to_string(),
            book_id: "b".to_owned(),
            spine_index,
            start_char: start,
            end_char: start + 4,
            quote_exact: quote.to_owned(),
            quote_prefix: String::new(),
            quote_suffix: String::new(),
            color: HighlightColor::Amber,
            note: note.to_owned(),
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn annotations_are_grouped_by_chapter_as_quotes_with_notes() {
        let titles = HashMap::from([(2usize, "存储与检索".to_owned())]);
        let markdown = annotations_markdown(
            "设计数据密集型应用",
            &[
                annotation(
                    2,
                    40,
                    "当给数据库数据时，\n它应当把数据保存下来。",
                    "见第 3 章。\n",
                ),
                annotation(2, 10, "复制", ""),
                annotation(5, 0, "一致性", "重点"),
            ],
            &titles,
        );
        assert_eq!(
            markdown,
            "# 设计数据密集型应用\n\
             \n\
             ## 存储与检索\n\
             \n\
             > 当给数据库数据时，\n\
             > 它应当把数据保存下来。\n\
             \n\
             见第 3 章。\n\
             \n\
             > 复制\n\
             \n\
             ## Chapter 6\n\
             \n\
             > 一致性\n\
             \n\
             重点\n"
        );
    }

    #[test]
    fn a_book_without_annotations_exports_to_its_title() {
        assert_eq!(annotations_markdown("空", &[], &HashMap::new()), "# 空\n");
    }
}
