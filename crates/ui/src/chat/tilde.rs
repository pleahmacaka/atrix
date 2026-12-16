use markdown::mdast::Node;

pub(super) fn literal(text: &str) -> String {
    let mut out = text.to_owned();
    if !out.contains('~') {
        return out;
    }

    loop {
        let mut marks = singles(&out);
        if marks.is_empty() {
            return out;
        }

        marks.sort_unstable_by(|a, b| b.cmp(a));
        for at in marks {
            out.insert(at, '\\');
        }
    }
}

fn singles(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    if let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) {
        collect(&root, text, &mut found);
    }

    found
}

fn collect(node: &Node, text: &str, found: &mut Vec<usize>) {
    if let Node::Delete(_) = node
        && let Some(at) = node.position()
        && let Some(rest) = text.get(at.start.offset..)
        && rest.starts_with('~')
        && !rest.starts_with("~~")
    {
        found.extend([at.start.offset, at.end.offset - 1]);
    }

    for child in node.children().into_iter().flatten() {
        collect(child, text, found);
    }
}
