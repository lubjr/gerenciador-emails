//! Comparing names and domains the way a person reads them: accents,
//! letters of other alphabets and digits that pass for letters count as
//! the letter they look like.

/// Text in lower case without accents, for comparing words.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(base_letter)
        .collect()
}

/// What a name or a label looks like, reduced to the letters `a` to `z`:
/// accents dropped, Cyrillic and Greek look-alikes and digits read as the
/// Latin letter they resemble, `rn` read as `m` and `vv` as `w`, and the
/// rest left out. `i`, `1` and `|` all read as `l`.
pub fn skeleton(text: &str) -> String {
    let letters: String = text
        .chars()
        .flat_map(char::to_lowercase)
        .map(base_letter)
        .map(look_alike)
        .filter(char::is_ascii_lowercase)
        .collect();
    letters.replace("rn", "m").replace("vv", "w")
}

/// Whether two skeletons are the same, or one letter apart when both are
/// long enough for one letter to be a trick rather than another name.
pub fn close(a: &str, b: &str) -> bool {
    a == b || (a.len().min(b.len()) >= 6 && distance(a, b) <= 1)
}

/// The name of a registrable domain without its suffix: `bancoaurora` for
/// `bancoaurora.example` and `loja` for `loja.com.br`.
pub fn name_of(registrable: &str) -> &str {
    registrable.split('.').next().unwrap_or_default()
}

fn base_letter(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

fn look_alike(c: char) -> char {
    match c {
        'а' | 'α' | '4' | '@' => 'a',
        'в' | 'β' | '8' => 'b',
        'с' | 'ϲ' => 'c',
        'ԁ' => 'd',
        'е' | 'ε' | '3' => 'e',
        'ɡ' | '9' => 'g',
        'һ' => 'h',
        'і' | 'ι' | 'i' | '1' | '|' | '!' | 'ӏ' | 'l' => 'l',
        'ј' => 'j',
        'к' | 'κ' => 'k',
        'м' => 'm',
        'п' | 'η' => 'n',
        'о' | 'ο' | '0' => 'o',
        'р' | 'ρ' => 'p',
        'ѕ' | '5' | '$' => 's',
        'т' | 'τ' | '7' => 't',
        'υ' => 'u',
        'ν' => 'v',
        'х' | 'χ' => 'x',
        'у' | 'γ' => 'y',
        other => other,
    }
}

/// Levenshtein distance, counted in characters.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, &left) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, &right) in b.iter().enumerate() {
            let cost = usize::from(left != right);
            current.push(
                (previous[j] + cost)
                    .min(previous[j + 1] + 1)
                    .min(current[j] + 1),
            );
        }
        previous = current;
    }
    previous[b.len()]
}
