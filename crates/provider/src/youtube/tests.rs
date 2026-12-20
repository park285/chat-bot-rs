use super::{Error, MAX_VIDEOS, canonical_url, extract};

const CANONICAL: &str = "https://www.youtube.com/watch?v=J-uSa6gguww";

#[test]
fn explicit_video_links_resolve_to_one_canonical_url() {
    for input in [
        "https://youtu.be/J-uSa6gguww?si=tracking&t=90 이 영상 요약해줘",
        "[영상](https://www.youtube.com/watch?v=J-uSa6gguww&list=playlist)\n끝까지 요약",
        "<https://m.youtube.com/shorts/J-uSa6gguww>를 요약",
        "https://www.youtube-nocookie.com/embed/J-uSa6gguww?start=90&end=120",
        "https://www.youtube.com/live/J-uSa6gguww. https://www.youtube.com/watch?v=J-uSa6gguww",
        "HTTPS://MUSIC.YOUTUBE.COM/watch?v=J-uSa6gguww#t=10",
    ] {
        assert_eq!(extract(input), Ok(vec![CANONICAL.to_owned()]), "{input}");
    }
}

#[test]
fn malformed_or_unsafe_video_links_are_rejected() {
    for input in [
        "https://youtube.com/watch?v=bad",
        "https://youtube.com/watch?v=J-uSa6gguww&v=aaaaaaaaaaa",
        "https://youtube.com:8443/watch?v=J-uSa6gguww",
        "https://credential@youtube.com/watch?v=J-uSa6gguww",
        "https://youtu.be/J-uSa6gguww/extra",
        "https://youtube.com/watch?v=J-uSa6gguw%0a",
        "https://youtu.be/J-uSa6gguww%ZZ",
        "https://youtube.com:not-a-port/watch?v=J-uSa6gguww",
        "https://youtube.com:80:90/watch?v=J-uSa6gguww",
    ] {
        assert_eq!(extract(input), Err(Error::InvalidVideoUrl), "{input}");
    }
}

#[test]
fn unrelated_links_are_ignored() {
    for input in [
        "https://youtube.com.evil.example/watch?v=J-uSa6gguww",
        "https://youtube.com@evil.example/watch?v=J-uSa6gguww",
        "https://www.youtube.com/@channel https://youtube.com/playlist?list=playlist",
        "https://127.0.0.1/video https://example.com/youtube.com/watch?v=J-uSa6gguww",
    ] {
        assert_eq!(extract(input), Ok(Vec::new()), "{input}");
    }
}

#[test]
fn the_video_limit_rejects_instead_of_truncating() {
    let links: Vec<String> = (0..=MAX_VIDEOS)
        .map(|index| format!("https://youtu.be/{index:011}"))
        .collect();
    let with_duplicate = [&links[..MAX_VIDEOS], &links[..1]].concat().join(" ");
    let found = extract(&with_duplicate).expect("ten distinct videos");
    assert_eq!(found.len(), MAX_VIDEOS);
    assert_eq!(
        found[MAX_VIDEOS - 1],
        "https://www.youtube.com/watch?v=00000000009"
    );
    assert_eq!(extract(&links.join(" ")), Err(Error::TooManyVideos));
}

#[test]
fn hosts_are_lowercased_with_unicode_simple_case_mapping() {
    for host in [
        "MUS\u{130}C.youtube.com",
        "www.youtube-nocoo\u{212a}ie.com",
        "youtube-nocoo%E2%84%AAie.com",
    ] {
        let url = format!("https://{host}/embed/J-uSa6gguww");
        assert_eq!(canonical_url(&url).as_deref(), Ok(CANONICAL), "{url}");
    }
    assert_eq!(
        canonical_url("https://mus\u{e9}c.youtube.com/embed/J-uSa6gguww"),
        Err(Error::NotVideo)
    );
}

#[test]
fn paths_and_queries_are_decoded_before_matching() {
    for url in [
        "https://www.youtube.com/%77atch?v=%4A-uSa6gguww",
        "https://www.youtube.com/watch/?%76=J-uSa6gguww&x=%zz",
        "https://www.youtube.com/shorts/J-uSa6gguww/",
        "https://www.youtube.com/watch?v=J-uSa6gguww&v;x=1",
        "https://www.youtube.com/shorts%2FJ-uSa6gguww",
        "https://www.youtube.com/shorts/J-uSa6gguww%2F",
    ] {
        assert_eq!(canonical_url(url).as_deref(), Ok(CANONICAL), "{url}");
    }
    for url in [
        "https://www.youtube.com/watch?v=J-uSa6gguw%2B",
        "https://www.youtube.com/watch?v=J-uSa6gguw+",
        "https://www.youtube.com/watch?v=J-uSa6gguww#%zz",
    ] {
        assert_eq!(canonical_url(url), Err(Error::InvalidVideoUrl), "{url}");
    }
}

#[test]
fn oversized_queries_are_treated_as_empty() {
    let url = format!(
        "https://youtube.com/watch?v=J-uSa6gguww{}",
        "&x".repeat(10_000)
    );
    assert_eq!(canonical_url(&url), Err(Error::InvalidVideoUrl));
    let url = format!(
        "https://youtube.com/watch?v=J-uSa6gguww{}",
        "&x".repeat(9_999)
    );
    assert_eq!(canonical_url(&url).as_deref(), Ok(CANONICAL));
}

#[test]
fn parse_failures_are_invalid_only_for_recognised_authorities() {
    for (url, want) in [
        (
            " https://youtube.com/watch?v=J-uSa6gguww",
            Error::InvalidVideoUrl,
        ),
        (
            "https://youtube.com/watch?v=J-uSa6gguww\u{1}",
            Error::InvalidVideoUrl,
        ),
        ("https://youtube.com:[80/watch", Error::InvalidVideoUrl),
        ("https://youtube.com[/watch", Error::NotVideo),
        ("//[zz]/a://youtube.com/", Error::InvalidVideoUrl),
        ("//[::1]/a://youtube.com/", Error::NotVideo),
        ("//[fe80::1%25en0]/a://youtube.com/", Error::NotVideo),
        ("http:youtube.com/watch?v=J-uSa6gguww", Error::NotVideo),
        (
            "ftp://youtube.com/watch?v=J-uSa6gguww",
            Error::InvalidVideoUrl,
        ),
        ("", Error::NotVideo),
    ] {
        assert_eq!(canonical_url(url), Err(want), "{url}");
    }
}

#[test]
fn hosts_resolve_as_the_client_reads_them() {
    for input in [
        "https://you%74u.be/J-uSa6gguww",
        "https://ｙｏｕｔｕ.ｂｅ/J-uSa6gguww",
        "https://youtu.be/J-uSa6gguw%77",
        "https://www.youtube.com/%77atch?v=J-uSa6gguww",
        "https://www.youtube.com/watch?v=J%2DuSa6gguww",
        "https://youtube-nocookie.com/embed/J-uSa6gguww#t=1\u{1}",
        "https://youtu.be/J-uSa6gguww#frag ",
        "https://www.youtube.com/watch%2F?v=J-uSa6gguww",
        "https://youtube.com/watch?v=%zz&v=J-uSa6gguww",
        "https://youtube.com/watch?v=J-uSa6gguww;x&v=J-uSa6gguww",
    ] {
        assert_eq!(canonical_url(input).as_deref(), Ok(CANONICAL), "{input:?}");
    }
}

#[test]
fn disguised_or_repaired_links_are_not_canonicalized() {
    for (input, want) in [
        (
            "https://youtube.com\\@evil.example/watch?v=J-uSa6gguww",
            Error::NotVideo,
        ),
        (
            "https://evil.example\\@youtube.com/watch?v=J-uSa6gguww",
            Error::InvalidVideoUrl,
        ),
        ("https://youtu.be/J-uSa6gguww\t", Error::InvalidVideoUrl),
        (" https://youtu.be/J-uSa6gguww", Error::InvalidVideoUrl),
        (
            "//[::1]/a://youtube.com/watch?v=J-uSa6gguww",
            Error::NotVideo,
        ),
        ("//youtube.com/watch?v=J-uSa6gguww", Error::InvalidVideoUrl),
        ("https://youtu.be/%zz", Error::InvalidVideoUrl),
        (
            "https://viewer@ｙｏｕｔｕ.ｂｅ/J-uSa6gguww",
            Error::InvalidVideoUrl,
        ),
        ("ftp://youtu.be/J-uSa6gguww", Error::InvalidVideoUrl),
        ("https://youtu.be:443/J-uSa6gguww", Error::InvalidVideoUrl),
    ] {
        assert_eq!(canonical_url(input), Err(want), "{input:?}");
    }
}
