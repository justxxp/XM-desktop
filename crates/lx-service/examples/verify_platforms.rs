//! 拿每个平台热歌榜第一首，真跑一遍「声称的档位 vs 文件实际的档位」。
//! 用法：cargo run -p lx-service --example verify_platforms -- <脚本路径>
use lx_core::models::MusicInfo;
use lx_service::audiocache::probe_len;
use lx_userapi::{parse_script_info, UserApiRuntime};
use std::time::Duration;

async fn first_song(src: &str) -> Result<MusicInfo> {
    macro_rules! go {
        ($m:ident) => {{
            let boards = $m::leaderboards().await?;
            let hot = boards
                .iter()
                .find(|b| b.name.contains("热歌") || b.name.contains("飙升") || b.name.contains("TOP"))
                .or_else(|| boards.first())
                .ok_or("这个平台没给榜单")?;
            let list = $m::leaderboard_list(&hot.bangid, 1).await?;
            let first = list.list.into_iter().next().ok_or("榜单是空的")?;
            println!("  榜单「{}」第一首：《{}》- {}", hot.name, first.name, first.singer);
            first
        }};
    }
    Ok(match src {
        "tx" => go!(lx_tx),
        "wy" => go!(lx_wy),
        "kg" => go!(lx_kg),
        "kw" => go!(lx_kw),
        "mg" => go!(lx_mg),
        other => return Err(format!("未知平台 {other}").into()),
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).ok_or("需要一个脚本路径")?;
    let script = std::fs::read_to_string(&path)?;
    let meta = parse_script_info(&script)?;
    let rt = UserApiRuntime::start(script, meta, tokio::runtime::Handle::current()).await?;

    for src in ["tx", "wy", "kg", "kw", "mg"] {
        println!("\n=== {src} ===");
        let song = match first_song(src).await {
            Ok(s) => s,
            Err(e) => {
                println!("  拿榜单失败：{e}");
                continue;
            }
        };
        let caps = rt.init.sources.get(src).map(|c| c.qualitys.join("/")).unwrap_or_default();
        println!("  脚本声明：{caps}");
        let meta_q: Vec<String> = song.meta.qualitys.iter().map(|q| format!("{}={}", q.ty, q.size.clone().unwrap_or_default())).collect();
        println!("  歌曲元数据：{}", if meta_q.is_empty() { "（没有）".into() } else { meta_q.join(" ") });

        // 从高到低逐档问一遍，看脚本给的是什么、文件实际是什么
        let mut landed: Option<(String, String)> = None;
        for want in ["master", "hires", "flac24bit", "flac", "320k"] {
            let t = std::time::Instant::now();
            match rt.music_url_timed(&song, want, Duration::from_secs(20)).await {
                Ok(url) => {
                    let bytes = probe_len(&url).await.unwrap_or(0);
                    let real = lx_service::settle_quality(&song, want, &url, bytes).await;
                    let head = if real == want { "名副其实" } else { "**降级**" };
                    println!(
                        "  {want:<10} → 实测 {real:<10} {:.1}MB {}ms {head}",
                        bytes as f64 / 1048576.0,
                        t.elapsed().as_millis()
                    );
                    if landed.is_none() && real == want {
                        landed = Some((want.to_string(), real));
                    }
                }
                Err(e) => println!("  {want:<10} → 失败 {}ms: {e}", t.elapsed().as_millis()),
            }
        }
        match landed {
            Some((w, _)) => println!("  下载选「{w}」会落到：{w}（真档位）"),
            None => {
                // 都不名副其实：下载会退到最好的那个降级结果
                println!("  **所有档位都名不副实**：下载只会拿到降级文件（按实测档位标）");
            }
        }
    }
    Ok(())
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
