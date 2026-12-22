use super::*;

#[test]
fn decodes_the_two_supported_routes_as_utf8() {
    assert_eq!(parse("aster://profile?profileName=%D0%A0%D0%B0%D0%B1%D0%BE%D1%82%D0%B0%20%26%20C++"), Some(UrlCommand::Profile("Работа & C++".into())));
    assert_eq!(parse("ASTER://open?path=C%3a%5cWork%20Notes%5c%23draft"), Some(UrlCommand::Open(r"C:\Work Notes\#draft".into())));
}

#[test]
fn rejects_unknown_routes_parameters_fragments_and_malformed_escapes() {
    for invalid in [
        "https://profile?profileName=X", "aster:profile?profileName=X",
        "aster://run?cmd=X", "aster://profile/path?profileName=X",
        "aster://profile?name=X", "aster://open?profileName=X",
        "aster://profile?profileName=X&profileName=Y", "aster://open?path=X#Y",
        "aster://open?path=", "aster://open?path=%20", "aster://open?path=a b",
        "aster://open?path=%0A", "aster://open?path=%0", "aster://open?path=%2z",
        "aster://open?path=%ff", "aster://open?path=%00", "aster://open?path=%",
    ] {
        assert_eq!(parse(invalid), None, "{invalid}");
    }
}

#[test]
fn open_refuses_network_and_device_paths() {
    for path in [
        r"\\host\share", "//host/share", r"\/host/share", r"/\host\share", r"\\?\UNC\host\share", "//?/UNC/host/share", r"\\?\C:\Work",
        r"\\.\pipe\name", "//./pipe/name", r"/\.\C:\", r"\??\UNC\host\share", "/??/UNC/host/share", r"\\", "%5C%5Chost%5Cshare", "%5c%2Fhost%2fshare",
        "%2F%2Fhost/share", "%5C%5C%3F%5CUNC%5Chost%5Cshare", "%5C%5C.%5Cpipe%5Cname", "%20%5C%5Chost%5Cshare", "%E2%80%83//host/share", "%5C%3F%3F%5CUNC%5Chost",
    ] {
        for url in [format!("aster://open?path={path}"), format!("ASTER://open?path={}", path.replace('\\', "%5C").replace('/', "%2f"))] {
            assert_eq!(parse(&url), None, "{url}");
            let args = ["aster".to_owned(), "url".to_owned(), url.clone()];
            assert!(matches!(crate::cli::parse(&args[1..], None), crate::cli::Parsed::Error(_)));
        }
    }
    for path in ["C:/Work", r"C:\Work", r"\Work", "/home/user", "/home//user", r"C:\\Work", "~/work", "work"] {
        assert_eq!(parse(&format!("aster://open?path={path}")), Some(UrlCommand::Open(path.into())), "{path}");
    }
}
