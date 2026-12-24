//! Passwords that are long enough and still among the first ones anybody tries. The list is short on
//! purpose: only what has [`crate::admin::MIN_PASSWORD_CHARS`] characters, or has them once digits
//! and signs stand around it.

/// In lower case, without the digits and signs around them.
const WORDS: &str = "
    password passwords passwort passwortpasswort passwordpassword mypassword meinpasswort password one
    motdepasse monmotdepasse contrasena contraseña contrasenya senha minhasenha palavrapasse parola
    parole haslo hasło mojehaslo sifre şifre parolam пароль мойпароль parol κωδικος κωδικός パスワード 密码
    wachtwoord losenord lösenord salasana heslo jelszo
    admin administrator adminadmin root rootroot user username benutzer default changeme changeit
    changethis changemenow letmein letmeinnow welcome welcomehome willkommen bienvenue bienvenido
    benvenuto witamy login master masterkey secret topsecret geheim supergeheim secretpassword access
    test tester testtest testing testpassword temp temporary guest gast demo example beispiel
    qwerty qwertyui qwertyuiop qwertyuiopasdfghjkl qwertyqwerty qwertz qwertzui qwertzuiop
    qwertzuiopü azerty azertyuiop asdf asdfgh asdfghjk asdfghjkl asdfghjklö asdfasdf asdfasdfasdf zxcvbn
    zxcvbnm yxcvbnm yxcvbnmasdf qweasdzxc qazwsx qazwsxedc qazwsxedcrfv йцукен йцукенгшщз
    abc abcd abcdef abcdefg abcdefgh abcabc aabbcc
    iloveyou iloveyouso iloveu loveyou loveme ichliebedich jetaime tequiero teamo tiamo kochamcie
    sunshine princess football baseball basketball superman batman spiderman starwars pokemon dragon
    monkey shadow michael michelle jennifer jordan charlie computer internet samsung google microsoft
    windows linux docker synology server nas backup backups mybackup meinbackup security sicherheit
    freedom whatever trustno trustnoone killer hunter ninja mustang corvette ferrari mercedes porsche
    liverpool arsenal chelsea barcelona realmadrid juventus bayern bayernmunchen bayernmünchen
    schalke dortmund galatasaray fenerbahce besiktas deutschland germany france espana italia polska
    turkiye türkiye brasil portugal россия summer winter spring autumn sommer herbst frühling
    correcthorsebatterystaple hallo hallohallo hello helloworld hellohello schatz schatzi
";
/// With digits in between.
const MIXED: &str = "
    1q2w3e4r5t 1q2w3e4r5t6y 1q2w3e4r5t6y7u 1qaz2wsx3edc 1qaz2wsx3edc4rfv qwe123qwe123 abc123abc123
    zaq12wsxcde3 q1w2e3r4t5 q1w2e3r4t5y6 123qweasdzxc 1qazxsw23edc 123456789a 123qwe123qwe
    a123456789 a1b2c3d4e5 p455w0rd123 1123581321 3141592653 31415926535 147258369 0147258369
    1472583690 789456123 7894561230 1234554321 123123123123 1231231234
";
const PRODUCT: &str = "hangarbackup";
/// Beside a name so few letters and digits are no password of their own.
const BESIDE_NAME: usize = 6;
const DIFFERENT: usize = 4;

/// Whether somebody who guesses would try it early. `name` is what the member is called.
pub fn is_common(password: &str, name: Option<&str>) -> bool {
    let lower = password.to_lowercase();
    let plain = letters(&lower);
    let mut different: Vec<char> = lower.chars().collect();
    different.sort_unstable();
    different.dedup();
    if different.len() < DIFFERENT || is_row(&plain) {
        return true;
    }
    if MIXED.split_whitespace().any(|one| one == plain) {
        return true;
    }
    let core = |text: &str| letters(text.trim_matches(|c: char| !c.is_alphabetic()));
    let is_word = |text: &str| !text.is_empty() && WORDS.split_whitespace().any(|one| one == text);
    if is_word(&core(&lower)) || is_word(&core(&spelled(&lower))) {
        return true;
    }
    let name = name.map(|name| letters(&name.to_lowercase()));
    [Some(PRODUCT.to_owned()), name]
        .into_iter()
        .flatten()
        .filter(|name| !name.is_empty())
        .any(|name| {
            let rest = plain.replace(&name, "");
            rest.len() < plain.len() && rest.chars().count() < BESIDE_NAME
        })
}

fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// `p@ssw0rd` is `password`.
fn spelled(text: &str) -> String {
    let letter = |c| match c {
        '@' | '4' => 'a',
        '0' => 'o',
        '$' | '5' => 's',
        '3' => 'e',
        '1' | '!' => 'i',
        '7' => 't',
        other => other,
    };
    // Digits at the end are digits.
    let end = text.trim_end_matches(|c: char| !c.is_alphabetic()).len();
    text[..end].chars().map(letter).collect()
}

/// `1234567890`, `0987654321`, `abcdefghij`.
fn is_row(plain: &str) -> bool {
    let steps = |forward: bool| {
        let next = move |one: char, other: char| {
            let (one, other) = if forward { (one, other) } else { (other, one) };
            u32::from(one) + 1 == u32::from(other) || (one, other) == ('9', '0')
        };
        plain
            .chars()
            .zip(plain.chars().skip(1))
            .all(|(one, other)| next(one, other))
    };
    steps(true) || steps(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_everybody_tries_first_is_common_and_a_sentence_is_not() {
        for common in [
            "Password123",
            "P@ssw0rd2024!",
            "passwort!!",
            "1234567890",
            "0987654321",
            "abcdefghij",
            "1111111111",
            "abababababab",
            "Qwertzuiop",
            "1q2w3e4r5t",
            "Hangar Backup",
            "hangar-backup-1",
            "  welcome 2025",
            "Sommer2026!",
        ] {
            assert!(is_common(common, None), "{common}");
        }
        for fine in [
            "correct horse battery",
            "a password of her own",
            "another good password",
            "my hangar has four doors",
            "kXv93-mmQz",
            "Tr4vel-Lamp-Oven",
        ] {
            assert!(!is_common(fine, Some("Anna")), "{fine}");
        }
    }

    #[test]
    fn a_name_is_no_password() {
        for common in [
            "annemarie1",
            "Anne-Marie 2024",
            "xxAnneMarie",
            "annemarieannemarie",
        ] {
            assert!(is_common(common, Some("Anne Marie")), "{common}");
        }
        assert!(!is_common("annemarie likes tea", Some("Anne Marie")));
        assert!(!is_common("nothing to do with it", Some("!")));
    }
}
