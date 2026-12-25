const PASSWORD_WORDS: [&str; 19] = [
    "password",
    "passwort",
    "mot de passe",
    "contraseña",
    "senha",
    "пароль",
    "hasło",
    "heslo",
    "lösenord",
    "adgangskode",
    "kata sandi",
    "parola",
    "wachtwoord",
    "salasana",
    "密码",
    "密碼",
    "パスワード",
    "암호",
    "비밀번호",
];

pub fn is_password_prompt(line: &str) -> bool {
    let line = line.rsplit('\n').next().unwrap_or("").trim_end();
    if !line.ends_with([':', '：']) {
        return false;
    }
    let line = line.to_lowercase();
    let Some(text) = line.strip_suffix([':', '：']) else {
        return false;
    };
    if text.contains("passphrase") {
        return false;
    }
    let text = text.trim_end();
    PASSWORD_WORDS.iter().any(|suffix| text.ends_with(suffix))
        || [
            "password for ",
            "пароль для ",
            "[sudo]",
            "[sudo: authenticate]",
        ]
        .iter()
        .any(|pattern| {
            text.split_once(pattern)
                .is_some_and(|(_, after)| !after.trim().is_empty())
        })
}

pub fn asks_for_the_password_of(prompt: &str, user: &str, host: &str) -> bool {
    const PLAIN: [&str; 12] = ["enter", "your", "the", "please", "s", "user", "account", "login", "unix", "ldap", "kerberos", "domain"];
    if !is_password_prompt(prompt) { return false; }
    let (user, host, label) = (user.to_lowercase(), host.to_lowercase(), prompt.trim().to_lowercase());
    let label = label.trim_end_matches([':', '：']).trim_end();
    let rest = label.strip_prefix("password for ").or_else(|| PASSWORD_WORDS.iter().find_map(|word| label.strip_suffix(word)));
    rest.is_some_and(|rest| {
        let mut words = rest.split(|c: char| c.is_whitespace() || "()@'’".contains(c)).filter(|word| !word.is_empty());
        words.all(|word| word == user || word == host || PLAIN.contains(&word))
    })
}

#[cfg(test)]
#[path = "../test/prompt.rs"]
mod tests;
