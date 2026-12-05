//! Live tests against music.163.com. Run with `cargo test -p lx-wy -- --nocapture`.

use lx_core::*;

fn show(m: &MusicInfo) -> String {
    let q: Vec<String> = m.meta.qualitys.iter().map(|q| format!("{}:{}", q.ty, q.size.as_deref().unwrap_or("-"))).collect();
    format!(
        "{} | {} - {} | {} | album {:?} ({:?}) | {} | pic {}",
        m.id,
        m.name,
        m.singer,
        m.interval.as_deref().unwrap_or("?"),
        m.meta.album_name,
        m.meta.album_id,
        q.join(","),
        m.meta.pic_url.as_deref().unwrap_or("-")
    )
}

fn check_song(m: &MusicInfo) {
    assert!(!m.name.is_empty() && !m.singer.is_empty(), "name/singer: {}", show(m));
    assert!(m.interval.is_some(), "interval: {}", show(m));
    assert_eq!(m.id, format!("wy_{}", m.meta.song_id));
}

async fn search_some() -> Vec<MusicInfo> {
    let mut list = vec![];
    for kw in ["周杰伦", "陈奕迅"] {
        let r = lx_wy::search(kw, 1, 30).await.expect("search");
        println!("search {kw}: total {} pages {} limit {} got {}", r.total, r.all_page, r.limit, r.list.len());
        for m in r.list.iter().take(3) {
            println!("  {}", show(m));
        }
        list.extend(r.list);
    }
    list
}

#[tokio::test]
async fn search_and_lyric() {
    let list = search_some().await;
    assert!(list.len() >= 5);
    for m in &list {
        check_song(m);
    }
    assert!(list.iter().filter(|m| !m.meta.qualitys.is_empty()).count() >= 5);

    let p2 = lx_wy::search("陈奕迅", 2, 20).await.expect("search p2");
    assert!(!p2.list.is_empty());
    assert_ne!(p2.list[0].id, list.iter().find(|m| m.singer.contains("陈奕迅")).map(|m| m.id.clone()).unwrap_or_default());

    let song = list.iter().find(|m| m.singer.contains("陈奕迅")).unwrap_or(&list[0]);
    let l = lx_wy::lyric(song).await.expect("lyric");
    let timed = l.lyric.lines().filter(|x| x.starts_with("[0") && x.len() > 11).count();
    println!("lyric of {}: {timed} timed lines, tlyric {}, rlyric {}, lxlyric {}", song.name,
        l.tlyric.is_some(), l.rlyric.is_some(), l.lxlyric.as_ref().map_or(0, |s| s.lines().count()));
    println!("{}", l.lyric.lines().take(12).collect::<Vec<_>>().join("\n"));
    assert!(timed >= 10);
}

#[tokio::test]
async fn lyric_per_word_and_translation() {
    // 孤勇者 has yrc (per-word); 晴天 has a translation track of empty lines (dropped).
    let mut m = MusicInfo::online("wy", "1901371647", "孤勇者", "陈奕迅");
    let l = lx_wy::lyric(&m).await.expect("lyric yrc");
    let lx = l.lxlyric.expect("lxlyric");
    println!("lxlyric sample:\n{}", lx.lines().skip(2).take(3).collect::<Vec<_>>().join("\n"));
    assert!(lx.lines().filter(|x| x.contains('<')).count() >= 10);
    assert!(l.lyric.lines().count() >= 10);

    m = MusicInfo::online("wy", "186016", "晴天", "周杰伦");
    let l = lx_wy::lyric(&m).await.expect("lyric plain");
    assert!(l.lyric.lines().count() >= 10);
    println!("晴天: lxlyric {} tlyric {:?}", l.lxlyric.is_some(), l.tlyric.as_deref().map(|s| s.len()));

    // An English song with a Chinese translation.
    let r = lx_wy::search("Taylor Swift Love Story", 1, 10).await.expect("search en");
    for s in r.list.iter().take(3) {
        if let Ok(l) = lx_wy::lyric(s).await {
            println!("{} - {}: tlyric {} lines, rlyric {}", s.name, s.singer,
                l.tlyric.as_ref().map_or(0, |t| t.lines().count()), l.rlyric.is_some());
            if let Some(t) = &l.tlyric {
                println!("  {}", t.lines().nth(5).unwrap_or(""));
            }
        }
    }
}

#[tokio::test]
async fn pic_and_tips_and_hot() {
    let mut m = MusicInfo::online("wy", "186016", "晴天", "周杰伦");
    let pic = lx_wy::pic(&m).await.expect("pic").expect("some pic");
    println!("pic: {pic}\nresized: {}", lx_wy::resize_pic(&pic, 600));
    assert!(pic.contains("music.126.net"));
    m.meta.pic_url = Some("x".into());
    assert_eq!(lx_wy::pic(&m).await.expect("pic").as_deref(), Some("x"));

    let tips = lx_wy::tip_search("晴天").await.expect("tips");
    println!("tips: {tips:?}");

    let hot = lx_wy::hot_search().await.expect("hot");
    println!("hot: {:?}", &hot[..hot.len().min(10)]);
    assert!(!hot.is_empty());
}

#[tokio::test]
async fn leaderboards() {
    let t = std::time::Instant::now();
    let boards = lx_wy::leaderboards().await.expect("boards");
    println!("{} boards, e.g. {:?}", boards.len(), boards.iter().take(4).map(|b| (&b.id, &b.name, b.pic.is_some())).collect::<Vec<_>>());
    assert!(!boards.is_empty());
    let r = lx_wy::leaderboard_list(&boards[0].bangid, 1).await.expect("board list");
    println!("{}: {} songs (total {}) in {:?}", boards[0].name, r.list.len(), r.total, t.elapsed());
    for m in r.list.iter().take(3) {
        println!("  {}", show(m));
    }
    assert!(r.list.len() >= 10);
    r.list.iter().for_each(check_song);

    // 热歌榜 (200 songs).
    let hot = lx_wy::leaderboard_list("3778678", 1).await.expect("hot board");
    println!("热歌榜: {} / {}", hot.list.len(), hot.total);
    assert!(hot.list.len() >= 100);
}

#[tokio::test]
async fn songlists() {
    let sorts = lx_wy::songlist_sorts();
    let tags = lx_wy::songlist_tags().await.expect("tags");
    println!("hot tags {:?}", tags.hot_tag.iter().map(|t| &t.name).collect::<Vec<_>>());
    for g in &tags.tags {
        println!("  {}: {} tags, e.g. {:?}", g.name, g.list.len(), g.list.iter().take(4).map(|t| &t.name).collect::<Vec<_>>());
    }
    assert!(!tags.tags.is_empty() && !tags.hot_tag.is_empty());

    let page = lx_wy::songlist_list(&sorts[0].id, "", 1).await.expect("list");
    println!("songlist_list: {} of {} (limit {})", page.list.len(), page.total, page.limit);
    for p in page.list.iter().take(3) {
        println!("  {} | {} | {} | {} plays | {:?} songs | {:?}", p.id, p.name, p.author, p.play_count, p.total, p.time);
    }
    assert!(!page.list.is_empty());

    let tagged = lx_wy::songlist_list("hot", &tags.tags[0].list[0].id, 2).await.expect("tagged list");
    println!("tag {}: page 2 has {}", tags.tags[0].list[0].name, tagged.list.len());

    let first = &page.list[0];
    let d = lx_wy::songlist_detail(&first.id, 1).await.expect("detail");
    println!("detail {}: {} / {} songs, info {:?}", first.name, d.list.len(), d.total, d.info);
    for m in d.list.iter().take(3) {
        println!("  {}", show(m));
    }
    assert!(!d.list.is_empty());

    // Share link form.
    let d2 = lx_wy::songlist_detail("https://music.163.com/#/playlist?id=3778678", 1).await.expect("link detail");
    println!("via link: {} songs ({})", d2.list.len(), d2.info.name);
    assert!(d2.list.len() >= 100);
}

#[tokio::test]
async fn big_songlist_paging() {
    // "1000首纯音乐" (~1239 tracks): exercises paging over 1000 and the song-detail fallback.
    let t = std::time::Instant::now();
    let d = lx_wy::songlist_detail("4862165155", 1).await.expect("detail");
    println!("{}: page 1 -> {} songs, total {} in {:?}", d.info.name, d.list.len(), d.total, t.elapsed());
    assert!(d.list.len() >= 900);
    assert!(d.total > 1000);
    let d2 = lx_wy::songlist_detail("4862165155", 2).await.expect("detail p2");
    println!("page 2 -> {} songs", d2.list.len());
    assert!(!d2.list.is_empty());
    assert!(d.list.iter().all(|m| m.id != d2.list[0].id));
}
