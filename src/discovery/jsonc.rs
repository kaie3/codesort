use serde_json::Value as Json;
pub(super) fn jsonc(s: &str) -> Result<Json, serde_json::Error> {
    let mut out = Vec::new();
    let mut string = false;
    let mut esc = false;
    let mut it = s.bytes().peekable();
    while let Some(b) = it.next() {
        if string {
            out.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                string = false;
            }
            continue;
        }
        match b {
            b'"' => {
                string = true;
                out.push(b);
            }
            b'/' if it.peek() == Some(&b'/') => {
                it.next();
                for c in it.by_ref() {
                    if c == b'\n' {
                        out.push(c);
                        break;
                    }
                }
            }
            b'/' if it.peek() == Some(&b'*') => {
                it.next();
                let mut prev = 0;
                for c in it.by_ref() {
                    if prev == b'*' && c == b'/' {
                        break;
                    }
                    prev = c;
                }
                out.push(b' ');
            }
            _ => out.push(b),
        }
    }
    string = false;
    esc = false;
    let mut clean = Vec::new();
    for (i, &b) in out.iter().enumerate() {
        if string {
            clean.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                string = false;
            }
            continue;
        }
        if b == b'"' {
            string = true;
        }
        if b == b','
            && matches!(
                out[i + 1..].iter().find(|c| !c.is_ascii_whitespace()),
                Some(b']' | b'}')
            )
        {
            continue;
        }
        clean.push(b);
    }
    serde_json::from_slice(&clean)
}
