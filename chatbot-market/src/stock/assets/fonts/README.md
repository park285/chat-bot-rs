# Pretendard font assets

These unmodified font files come from the official Pretendard v1.3.9 release:

- Release: https://github.com/orioncactus/pretendard/releases/tag/v1.3.9
- Archive: `Pretendard-1.3.9.zip`
- Archive SHA256: `04be351a74d6bf7d60c480a3087e51d185485d35a52023142af1df19eb8c428a`
- Source paths: `public/static/alternative/Pretendard-Regular.ttf` and `public/static/alternative/Pretendard-SemiBold.ttf`
- License source: https://github.com/orioncactus/pretendard/blob/v1.3.9/LICENSE

Pinned file checksums:

```text
6d0af5258997aec7354a6e340fc2325ba321c410ca48b3af858c8c3d6e92a324  Pretendard-Regular.ttf
5e1c548732af70873103066c16e1369b9a8a871f0b38c321a1d5bc73e43cea2d  Pretendard-SemiBold.ttf
d31ddd9f2bed32fd7e302a205cf2380ba0de6529152d239ef99cfb6f261bfc04  OFL-1.1.txt
```

The fonts are embedded into the `chat-bot` binary (`chatbot-market/src/stock/render/font.rs`). The runtime must not depend on a system font installation.
