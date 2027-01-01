use regex::Regex;

fn encode(mut value: usize, radix: usize) -> String {
    let mut digits = Vec::new();
    loop {
        let digit = value % radix;
        value /= radix;
        digits.push(if digit > 35 {
            char::from(u8::try_from(digit + 29).unwrap_or(b'?'))
        } else {
            char::from_digit(u32::try_from(digit).unwrap_or(0), 36).unwrap_or('?')
        });
        if value == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

fn quoted(script: &str, start: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = script[start..].char_indices();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '\\' => {
                if let Some((_, escaped)) = chars.next() {
                    out.push(escaped);
                }
            }
            '\'' => return Some((out, start + offset + 1)),
            _ => out.push(ch),
        }
    }
    None
}

pub(crate) fn unpack(script: &str) -> Option<String> {
    let call = script.find("}('")? + 3;
    let (data, after) = quoted(script, call)?;
    let rest = &script[after..];
    let rest = rest.strip_prefix(',')?;
    let (radix, rest) = rest.split_once(',')?;
    let (_, rest) = rest.split_once(',')?;
    let (dictionary, _) = quoted(rest, 1)?;
    let radix = radix.parse::<usize>().ok()?;
    if radix == 0 {
        return None;
    }
    let words: Vec<&str> = dictionary.split('|').collect();
    let mut mapping = Vec::new();
    for (index, word) in words.iter().enumerate() {
        if !word.is_empty() {
            mapping.push((encode(index, radix), (*word).to_owned()));
        }
    }
    let mut out = data;
    for (word, replacement) in mapping.iter().rev() {
        let pattern = format!(r"\b{}\b", regex::escape(word));
        if let Ok(regex) = Regex::new(&pattern) {
            out = regex.replace_all(&out, replacement.as_str()).into_owned();
        }
    }
    Some(out)
}

pub(crate) fn eval_string_expression(expression: &str) -> Option<String> {
    let mut out = String::new();
    for part in expression.split('+') {
        let part = part.trim();
        let quote = part.chars().next()?;
        if quote != '\'' && quote != '"' || !part.ends_with(quote) || part.len() < 2 {
            return None;
        }
        let inner = &part[1..part.len() - 1];
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                out.push(chars.next()?);
            } else {
                out.push(ch);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_the_reader_script() {
        let script = "eval(function(p,a,c,k,e,d){e=function(c){return(c<a?\"\":e(parseInt(c/a)))+((c=c%a)>35?String.fromCharCode(c+29):c.toString(36))};if(!''.replace(/^/,String)){while(c--)d[e(c)]=k[c]||e(c);k=[function(e){return d[e]}];e=function(){return'\\\\w+'};c=1;};while(c--)if(k[c])p=p.replace(new RegExp('\\\\b'+e(c)+'\\\\b','g'),k[c]);return p;}('2 1=\\'\\'+\\'0\\'+\\'4\\';',4,4,'|guidkey|var|'.split('|'),0,{}))";
        assert_eq!(unpack(script).as_deref(), Some("var guidkey=''+'0'+'4';"));
    }

    #[test]
    fn concatenates_literal_strings() {
        assert_eq!(
            eval_string_expression("''+'0'+'4'+'9e'").as_deref(),
            Some("049e")
        );
        assert_eq!(eval_string_expression("guidkey"), None);
    }
}
