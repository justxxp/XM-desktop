//! 一次性排查：加载真实的豆包定制聚合音源（lx-source.js），看初始化是否成功。
//! 临时诊断用，不进常规测试集。

use lx_core::MusicInfo;
use lx_userapi::{parse_script_info, UserApiRuntime};

#[tokio::test(flavor = "multi_thread")]
async fn load_doubao_source() {
    let script = match std::fs::read_to_string("C:/Users/V9/AppData/Local/Temp/lxsource.js") {
        Ok(s) => s,
        Err(e) => {
            eprintln!("跳过：找不到脚本文件（{e}）");
            return;
        }
    };
    eprintln!("script len: {}", script.len());
    let meta = match parse_script_info(&script) {
        Ok(m) => m,
        Err(e) => panic!("parse_script_info 失败: {e:#}"),
    };
    eprintln!("meta: {} / {}", meta.name, meta.version);
    match UserApiRuntime::start(script, meta, tokio::runtime::Handle::current()).await {
        Ok(rt) => {
            eprintln!("== 初始化成功 ==");
            eprintln!("platforms: {}", rt.init.sources.len());
            for (k, v) in &rt.init.sources {
                eprintln!("  {} -> actions {:?}, qualitys {:?}", k, v.actions, v.qualitys);
            }
            // 真实取链一次（kw 320k，晴天）：验证 request/链路/网络全通
            let mut info = MusicInfo::online("kw", "228908", "晴天", "周杰伦");
            info.meta.album_name = "叶惠美".into();
            match rt.music_url(&info, "320k").await {
                Ok(url) => eprintln!("== 取链成功: {} ==", &url[..url.len().min(120)]),
                Err(e) => eprintln!("== 取链失败: {e:#} =="),
            }
        }
        Err(e) => panic!("runtime start 失败: {e:#}"),
    }
}
