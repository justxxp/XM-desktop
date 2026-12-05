//! Live tests against the real Kuwo endpoints. Run with `--nocapture` to see samples.

use lx_core::MusicInfo;

fn show(tag: &str, m: &MusicInfo) {
    let q: Vec<String> = m.meta.qualitys.iter().map(|q| format!("{}:{}", q.ty, q.size.clone().unwrap_or_default())).collect();
    println!(
        "{tag} {} | {} - {} | {} | album {:?} ({:?}) | pic {:?} | {}",
        m.id, m.name, m.singer, m.interval.clone().unwrap_or_default(), m.meta.album_name, m.meta.album_id, m.meta.pic_url, q.join(" ")
    );
}

fn check_song(m: &MusicInfo) {
    assert!(!m.name.is_empty() && !m.singer.is_empty(), "{m:?}");
    assert!(!m.name.contains("&amp;") && !m.name.contains("&nbsp;"), "{m:?}");
    assert_eq!(m.id, format!("kw_{}", m.meta.song_id));
}

#[tokio::test]
async fn search_and_lyric() {
    let r = lx_kw::search("周杰伦", 1, 20).await.expect("search");
    println!("search total {} pages {} got {}", r.total, r.all_page, r.list.len());
    assert!(r.list.len() >= 5);
    for m in r.list.iter().take(5) {
        show("search", m);
        check_song(m);
        assert!(m.interval.as_deref().is_some_and(|i| i.len() == 5 && i.contains(':')), "{m:?}");
        assert!(!m.meta.qualitys.is_empty(), "{m:?}");
    }

    let song = &r.list[0];
    let l = lx_kw::lyric(song).await.expect("lyric");
    let timed = l.lyric.lines().filter(|l| l.starts_with("[0") || l.starts_with("[1")).count();
    println!("lyric {} timed lines; first:\n{}", timed, l.lyric.lines().take(12).collect::<Vec<_>>().join("\n"));
    if let Some(lx) = &l.lxlyric {
        println!("lxlyric sample:\n{}", lx.lines().filter(|l| l.starts_with("[0")).take(3).collect::<Vec<_>>().join("\n"));
    }
    assert!(timed >= 10);
    assert!(!l.lyric.contains("<"), "word tags must be stripped");
    assert!(l.lxlyric.as_deref().is_some_and(|x| x.contains(">")), "kuwo lrcx should give per-word lyric");

    let mut bare = song.clone();
    bare.meta.pic_url = None;
    let pic = lx_kw::pic(&bare).await.expect("pic");
    println!("pic {:?} (search had {:?}) -> 600: {}", pic, song.meta.pic_url, lx_kw::resize_pic(pic.as_deref().unwrap_or(""), 600));
    assert!(pic.is_some_and(|p| p.starts_with("https://")));
}

#[tokio::test]
async fn translated_lyric() {
    let r = lx_kw::search("Lemon 米津玄師", 1, 5).await.expect("search");
    let l = lx_kw::lyric(&r.list[0]).await.expect("lyric");
    let t = l.tlyric.expect("Lemon has a Chinese translation on kuwo");
    println!("tlyric sample:\n{}", t.lines().filter(|l| l.starts_with("[0")).take(4).collect::<Vec<_>>().join("\n"));
    assert!(t.lines().filter(|l| l.starts_with("[0")).count() >= 10);
    assert!(!t.contains("<0,0>"));
}

#[tokio::test]
async fn suggestions_and_hot() {
    let tips = lx_kw::tip_search("周杰").await.expect("tips");
    println!("tips {:?}", &tips[..tips.len().min(6)]);
    assert!(!tips.is_empty());
    let hot = lx_kw::hot_search().await.expect("hot");
    println!("hot {} {:?}", hot.len(), &hot[..hot.len().min(6)]);
    assert!(!hot.is_empty());
}

#[tokio::test]
async fn boards() {
    let boards = lx_kw::leaderboards().await.expect("boards");
    let with_pic = boards.iter().filter(|b| b.pic.is_some()).count();
    println!("boards {} ({} with pic); first {:?}", boards.len(), with_pic, boards[0]);
    assert!(!boards.is_empty());
    let r = lx_kw::leaderboard_list(&boards[0].bangid, 1).await.expect("board list");
    println!("board {} total {} limit {} got {}", boards[0].name, r.total, r.limit, r.list.len());
    for m in r.list.iter().take(3) {
        show("board", m);
        check_song(m);
    }
    assert!(r.list.len() >= 10);
    let p2 = lx_kw::leaderboard_list(&boards[0].bangid, 2).await.expect("board page 2");
    println!("board page 2 got {}, first {}", p2.list.len(), p2.list.first().map(|m| m.name.as_str()).unwrap_or(""));
}

#[tokio::test]
async fn songlists() {
    let tags = lx_kw::songlist_tags().await.expect("tags");
    println!(
        "hot tags {:?}\ngroups {:?}",
        tags.hot_tag.iter().map(|t| format!("{}={}", t.name, t.id)).collect::<Vec<_>>(),
        tags.tags.iter().map(|g| format!("{}({})", g.name, g.list.len())).collect::<Vec<_>>()
    );
    assert!(!tags.tags.is_empty() && !tags.hot_tag.is_empty());

    let sorts = lx_kw::songlist_sorts();
    let page = lx_kw::songlist_list(&sorts[0].id, "", 1).await.expect("songlist list");
    println!("square total {} limit {} got {}; first {:?}", page.total, page.limit, page.list.len(), page.list[0]);
    assert!(!page.list.is_empty());

    let d = lx_kw::songlist_detail(&page.list[0].id, 1).await.expect("detail");
    println!("detail {:?} total {} limit {} got {}", d.info, d.total, d.limit, d.list.len());
    for m in d.list.iter().take(3) {
        show("detail", m);
        check_song(m);
    }
    assert!(!d.list.is_empty());

    // a tag list (type 10000) and a zone (type 43) with albums mixed in
    let tagged = tags.hot_tag.iter().find(|t| t.id.ends_with("-10000")).expect("10000 tag");
    let tp = lx_kw::songlist_list("new", &tagged.id, 1).await.expect("tag list");
    println!("tag {} total {} got {}", tagged.name, tp.total, tp.list.len());
    assert!(!tp.list.is_empty());
    let zone = tags.tags.iter().flat_map(|g| g.list.iter()).find(|t| t.id.ends_with("-43")).expect("zone tag");
    let zp = lx_kw::songlist_list("new", &zone.id, 1).await.expect("zone list");
    println!("zone {} got {}: {:?}", zone.name, zp.list.len(), zp.list.iter().take(3).map(|i| &i.id).collect::<Vec<_>>());
    assert!(!zp.list.is_empty());
    if let Some(album) = zp.list.iter().find(|i| i.id.starts_with("digest-13__")) {
        let a = lx_kw::songlist_detail(&album.id, 1).await.expect("album detail");
        println!("album {:?} got {}", a.info.name, a.list.len());
        show("album", &a.list[0]);
        assert!(!a.list.is_empty());
    }
}

#[tokio::test]
async fn detail_by_link() {
    let d = lx_kw::songlist_detail("http://www.kuwo.cn/playlist_detail/3678442295", 1).await.expect("link");
    println!("link -> {} songs, {}", d.list.len(), d.info.name);
    assert!(!d.list.is_empty());
    let b = lx_kw::songlist_detail("https://h5app.kuwo.cn/m/bodian/collection.html?uid=0&playlistId=20000000&source=4&ownerId=", 1)
        .await
        .expect("bodian");
    println!("bodian -> {} songs (total {}, limit {}), {:?}", b.list.len(), b.total, b.limit, b.info.name);
    if let Some(m) = b.list.first() {
        show("bodian", m);
    }
    assert!(!b.list.is_empty());
}

/// Slow (43 requests): which charts in LX's fixed list still answer. `cargo test -- --ignored`.
#[tokio::test]
#[ignore]
async fn all_boards_answer() {
    let mut dead = vec![];
    for b in lx_kw::leaderboards().await.expect("boards") {
        match lx_kw::leaderboard_list(&b.bangid, 1).await {
            Ok(r) if !r.list.is_empty() => println!("{} {} -> {}/{}", b.bangid, b.name, r.list.len(), r.total),
            other => {
                println!("{} {} -> DEAD {:?}", b.bangid, b.name, other.err());
                dead.push(b.name);
            }
        }
    }
    println!("dead: {dead:?}");
}
