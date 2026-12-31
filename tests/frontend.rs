//! Console contracts without a browser, a credential file or an external site.
//! Node is the interpreter for the shipped frontend functions. Inputs and all
//! expectations live here, in Rust.
use serde_json::{Value, json};
use std::process::Command;

const SCRIPT: &str = include_str!(concat!(env!("OUT_DIR"), "/admin.js"));
const ADMIN: &str = include_str!(concat!(env!("OUT_DIR"), "/admin.html"));
const DIRECTORY: &str = include_str!(concat!(env!("OUT_DIR"), "/download-i18n.js"));
const CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/admin.css"));

fn js(expression: &str, input: Value) -> Value {
    let output=Command::new("node").args(["-e",&format!(
        "const input=JSON.parse(process.argv[1]);(async()=>{{{expression}}})().then(result=>console.log(JSON.stringify(result)))"
    ),&input.to_string()]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn guest_screen_tries_silent_then_shows_the_dialog_and_falls_back_only_once() {
    let sign_in = include_str!(concat!(env!("OUT_DIR"), "/signin.js"));
    let output = js(
        r#"
      const run=async mode=>{
        const elements={}, paths=[], headers=[], calls=[], dialog=[], routes=[]
        const node=id=>elements[id]??={hidden:false,open:false,textContent:'',
          showModal(){this.open=true;dialog.push('shown')},close(){this.open=false;dialog.push('closed')},
          addEventListener(e,fn){this[e]=fn},focus(){}}
        const document={getElementById:node,querySelector:s=>node(s.slice(1))}
        const location={replace:to=>routes.push(to)}
        const matchMedia=()=>({matches:false,addEventListener(){}})
        const fetch=async (url,config)=>{
          paths.push([url,JSON.parse(config.body)]);headers.push([config.redirect,config.credentials,config.referrerPolicy])
          const start=url.endsWith('/start')
          const status=start?(mode==='stale'?409:200):mode==='denied'?403:mode==='failed'?503:204
          return {status,ok:status<300,json:async()=>start?{request:'ticket'}:{error:'access_denied'}}
        }
        const window={location,matchMedia,addEventListener(){}}
        if(mode!=='missing')window.DN7ID={create:options=>({
          setTheme(){},close(){},destroy(){},
          async init(cfg){
            calls.push(cfg)
            const ticket=await options.start({action:'login',screen_hint:'login',silent:true,dn7_watch:false})
            if(ticket?.error || ticket?.status)return {status:ticket.error||ticket.status}
            if(mode==='unready'){await options.fallback();return {status:'fallback'}}
            if(mode==='iframe'||mode==='cancelled'){
              options.onOpen({action:'login'});options.onClose({action:'login'})
              if(mode==='cancelled')return {status:'cancelled'}
            }
            const v=await options.complete({request:'ticket',receipt:'result',action:'login',silent:mode!=='iframe'})
            return {status:v?.error||v?.status||'complete'}
          }
        })}
        eval(input)
        await new Promise(resolve=>setImmediate(resolve))
        return {paths,headers,calls,dialog,routes,text:Object.values(elements).map(e=>e.textContent).join(' ')}
      }
      return await Promise.all(['silent','iframe','unready','missing','denied','cancelled','stale','failed'].map(run))
    "#,
        json!(sign_in),
    );
    for i in [0, 1] {
        assert_eq!(output[i]["calls"], json!([{"protected":true}]));
        assert_eq!(output[i]["routes"], json!(["/admin/"]));
        assert_eq!(output[i]["paths"][0][0], "/admin/oidc/browser/start");
        assert_eq!(
            output[i]["paths"][1],
            json!(["/admin/oidc/browser/complete",{"request":"ticket","receipt":"result"}])
        );
        assert_eq!(
            output[i]["headers"],
            json!([
                ["error", "same-origin", "strict-origin"],
                ["error", "same-origin", "strict-origin"]
            ])
        );
    }
    assert_eq!(output[0]["dialog"], json!([]));
    assert_eq!(output[1]["dialog"], json!(["shown", "closed"]));
    for i in [2, 3] {
        assert_eq!(output[i]["routes"], json!(["/admin/oidc/login"]));
    }
    for i in [4, 5, 6, 7] {
        assert_eq!(output[i]["routes"], json!([]));
    }
    assert!(output[4]["text"].as_str().unwrap().contains("无管理权限"));
    assert!(output[5]["text"].as_str().unwrap().contains("已取消"));
    assert!(output[6]["text"].as_str().unwrap().contains("已变化"));
    assert!(output[7]["text"].as_str().unwrap().contains("暂不可用"));
}

#[test]
fn bundled_frontends_parse_and_never_offer_a_password_fallback() {
    for source in [
        SCRIPT,
        DIRECTORY,
        include_str!(concat!(env!("OUT_DIR"), "/charts.js")),
    ] {
        let output = Command::new("node")
            .args(["--check", "--input-type=commonjs", "-"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map(|mut child| {
                use std::io::Write;
                child
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(source.as_bytes())
                    .unwrap();
                child.wait().unwrap()
            })
            .unwrap();
        assert!(output.success());
    }
    for legacy in [
        "type=\"password\"",
        "账号与密码",
        "api('/login'",
        "api('/account'",
        "/api/password",
        "localStorage",
        "sessionStorage",
        "rail-art",
    ] {
        assert!(
            !SCRIPT.contains(legacy) && !ADMIN.contains(legacy),
            "{legacy}"
        );
    }
    assert_eq!(ADMIN.matches("id=\"logout\"").count(), 1);
    assert_eq!(ADMIN.matches("data-tab=").count(), 4);
    for text in [
        "账号中心",
        "退出调试",
        "全域退出",
        "DN7-ID",
        "修改资料",
        "安全设置",
        "后台访问权限",
        "搜索身份组名称",
        "刷新身份组",
    ] {
        assert!(SCRIPT.contains(text), "{text}");
    }
    assert!(!SCRIPT.contains("UUID"));
    for title in ["项目数", "文件数", "下载次数", "独立下载 IP 数", "下载流量"] {
        assert!(SCRIPT.contains(title));
    }
    let overview = SCRIPT
        .split_once("function overview(")
        .unwrap()
        .1
        .split_once("function projectList(")
        .unwrap()
        .0;
    assert!(!overview.contains("新建项目"));
    let history = SCRIPT
        .split_once("function remember(")
        .unwrap()
        .1
        .split_once("function restorePage(")
        .unwrap()
        .0;
    assert!(
        !history.contains("identity") && !history.contains("secret") && !history.contains("cookie")
    );
    assert!(history.contains("catalog") && history.contains("periods"));
    for css in [CSS, include_str!(concat!(env!("OUT_DIR"), "/download.css"))] {
        assert!(css.contains("prefers-color-scheme"));
        assert_eq!(css.matches('{').count(), css.matches('}').count());
        assert!(!css.contains("@import"));
    }
    assert!(
        CSS.contains("appearance: none")
            && CSS.contains(".dropdown svg")
            && CSS.contains("translateY(-50%)")
    );
    assert!(SCRIPT.contains("DN7_CLASSIFY_KEY") && SCRIPT.contains("secrets.DN7_DISTRIBUTION_KEY"));
}

#[test]
fn the_full_locale_table_uses_browser_preferences_without_touching_urls() {
    let languages = [
        ("zh-CN", "zh-Hans", "名称"),
        ("zh-Hant-HK", "zh-Hant", "名稱"),
        ("zh-TW", "zh-Hant", "名稱"),
        ("zh-Hans-TW", "zh-Hans", "名称"),
        ("fr-CA", "fr", "Nom"),
        ("ja", "ja", "名前"),
        ("de-AT", "de", "Name"),
        ("ar", "ar", "الاسم"),
        ("es", "es", "Nombre"),
        ("ko", "ko", "이름"),
        ("pt-BR", "pt", "Nome"),
        ("it", "it", "Nome"),
        ("nl", "nl", "Naam"),
        ("ru", "ru", "Имя"),
        ("pl", "pl", "Nazwa"),
        ("tr", "tr", "Ad"),
        ("hi", "hi", "नाम"),
        ("id", "id", "Nama"),
        ("vi", "vi", "Tên"),
        ("th", "th", "ชื่อ"),
        ("uk", "uk", "Назва"),
        ("sv", "sv", "Namn"),
        ("xx", "en", "Name"),
    ];
    let source = DIRECTORY
        .split_once("  const keys =")
        .unwrap()
        .1
        .split_once("  document.getElementById")
        .unwrap()
        .0;
    let mut inputs: Vec<_> = languages.iter().map(|(l, _, _)| json!(["xx", l])).collect();
    inputs.extend([json!([]), Value::Null]);
    let result = js(
        &format!(
            r#"
        const navigator={{}},keys={source}
        return [keys,messages,input.map(languages=>{{navigator.languages=languages;return preferredLanguage()}})]
    "#
        ),
        json!(inputs),
    );
    let keys = result[0].as_array().unwrap();
    let messages = result[1].as_object().unwrap();
    assert_eq!(messages.len(), 21);
    let name = keys.iter().position(|v| v == "name").unwrap();
    for (i, (_, lang, label)) in languages.iter().enumerate() {
        assert_eq!(result[2][i], *lang);
        let values = messages[*lang].as_array().unwrap();
        assert_eq!(values.len(), keys.len(), "{lang}");
        assert!(
            values
                .iter()
                .all(|v| v.as_str().is_some_and(|v| !v.trim().is_empty()))
        );
        assert_eq!(values[name], *label);
    }
    for i in languages.len()..inputs.len() {
        assert_eq!(result[2][i], "en");
    }
    assert!(DIRECTORY.contains("lang === 'ar' ? 'rtl' : 'ltr'"));
    for change in [
        "location.href",
        "location.replace",
        "location.assign",
        "history.",
        "fetch(",
    ] {
        assert!(!DIRECTORY.contains(change));
    }
}

#[test]
fn only_trusted_foreground_requests_mark_activity() {
    let actual = js(
        r#"
        const {activityMarker}=require('./web/admin/identity.js')
        const later=[], activity=activityMarker(fn=>later.push(fn))
        return input.map(action=>{
            if(typeof action==='boolean')return activity.record({isTrusted:action})
            if(action===null)return later.forEach(fn=>fn())
            return activity.take(action)
        })
    "#,
        json!([
            false,
            "/projects",
            true,
            "/me",
            "/changes",
            "/settings",
            "/settings/proxy",
            true,
            null,
            "/projects"
        ]),
    );
    assert_eq!(
        actual,
        json!([
            null, false, null, false, false, true, false, null, null, false
        ])
    );
}

#[test]
fn live_changes_refresh_identity_debug_does_not_poll_and_a_denial_stops() {
    for (recheck, watch, replies, expected) in [
        (
            false,
            true,
            json!([{"changed":false},{"changed":true},{"nickname":"Updated"}]),
            json!(["/changes", "/changes", "/me", "Updated"]),
        ),
        (
            true,
            false,
            json!([{"nickname":"Debug"}]),
            json!(["/me", "Debug"]),
        ),
        (true, true, json!([{"error":403}]), json!(["/me", 403])),
        (
            true,
            true,
            json!([{"stop":true,"nickname":"Ignored"}]),
            json!(["/me"]),
        ),
    ] {
        let events = js(
            r#"
            const {identityMonitor}=require('./web/admin/identity.js')
            const events=[]
            const monitor=identityMonitor(async path=>{
                events.push(path)
                const reply=input.replies.shift()
                if(reply.error)throw reply
                if(reply.stop)monitor.stop()
                return reply
            },me=>{events.push(me.nickname);monitor.stop()},err=>events.push(err.error))
            await monitor.start(input.recheck,input.watch)
            return events
        "#,
            json!({"recheck":recheck,"watch":watch,"replies":replies}),
        );
        assert_eq!(events, expected);
    }
}

#[test]
fn a_policy_denial_rechecks_the_current_role_without_retrying_the_write() {
    // Run the shipped request handler with a local transport and no DOM.
    let request = &SCRIPT
        [SCRIPT.find("async function api(").unwrap()..SCRIPT.find("function form(").unwrap()];
    let observed = js(
        &format!(
            r#"
            {request}
            const blocked = false, activity = {{ take: () => false }}
            const events = []
            const fetch = async (path, options) => {{
                if (options.referrerPolicy!=='strict-origin') throw Error("missing request origin policy")
                events.push([options.method,path])
                return {{ok:false,status:403}}
            }}
            const resume = () => events.push('recheck')
            const suspend = status => events.push(['stop',status])
            for (const [path, method] of input) {{
                try {{ await api(path, undefined, method) }}
                catch (e) {{ events.push(e.status) }}
            }}
            return events
            "#
        ),
        json!([
            ["/settings/access", "PUT"],
            ["/settings/access", "GET"],
            ["/projects", "GET"]
        ]),
    );
    assert_eq!(
        observed,
        json!([
            ["PUT", "/admin/api/settings/access"],
            "recheck",
            403,
            ["GET", "/admin/api/settings/access"],
            "recheck",
            403,
            ["GET", "/admin/api/projects"],
            ["stop", 403],
            403
        ])
    );
}

#[test]
fn only_production_system_admins_can_delegate_access() {
    let states = js(
        r#"
        const {canDelegate}=require('./web/admin/identity.js')
        return input.map(canDelegate)
    "#,
        json!([
            {"is_system_admin":true,"debug":false},
            {"is_system_admin":true,"debug":true},
            {"is_system_admin":false,"debug":false},
            {"super_admin":true,"admin":true,"debug":false},
            {"is_system_admin":"true","debug":false},
            {"is_system_admin":true},{},null
        ]),
    );
    assert_eq!(
        states,
        json!([true, false, false, false, false, false, false, false])
    );
}

#[test]
fn group_picker_preserves_provider_order_even_after_a_rename_or_selection() {
    let state = js(
        r#"
        const {groupSelection}=require('./web/admin/identity.js')
        return groupSelection(input)
        "#,
        json!({"items":[
            {"id":"sys","name":"系统管理员"},{"id":"op","name":"DN7-ID 管理员"},
            {"id":"new","name":"Zebra"},{"id":"existing","name":"Alpha"}
        ],"groups":["existing","removed"]}),
    );
    assert_eq!(state["stale"], 1);
    assert_eq!(
        state["items"],
        json!([
            {"id":"sys","name":"系统管理员","selected":false},
            {"id":"op","name":"DN7-ID 管理员","selected":false},
            {"id":"new","name":"Zebra","selected":false},
            {"id":"existing","name":"Alpha","selected":true}
        ])
    );
    assert!(SCRIPT.contains("canDelegate(identity)") && SCRIPT.contains("groupSelection("));
}

#[test]
fn group_directory_refresh_preserves_edits_by_id_and_includes_new_groups() {
    let updated = js(
        r#"
        const {groupSelection} = require('./web/admin/identity.js')
        return groupSelection(input.directory, new Map(input.changes))
        "#,
        json!({
            "directory": {
                "groups":["a","removed","server"],
                "items":[
                    {"id":"a","name":"Administrator"},
                    {"id":"b","name":"Release"},
                    {"id":"server","name":"Operations"},
                    {"id":"new","name":"Release"}
                ]
            },
            "changes": [["a",false],["b",true]]
        }),
    );
    let items = updated["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    for item in items {
        let selected = matches!(item["id"].as_str(), Some("b" | "server"));
        assert_eq!(item["selected"], selected);
    }
    assert_eq!(updated["stale"], 1);
}

#[test]
fn catalog_pagination_search_and_sort_do_not_mutate_other_views() {
    let projects:Vec<_>=(1..=50).map(|n|json!({"slug":format!("client-{n}"),"name":format!("Sample {n}"),"downloads":n,"last_update":51-n,"enabled":n%2==1})).collect();
    let cases = [
        json!({}),
        json!({"pageSize":10,"page":2}),
        json!({"pageSize":20}),
        json!({"pageSize":50}),
        json!({"pageSize":10,"query":"CLIENT-2","page":2}),
        json!({"order":"downloads","desc":true,"status":"disabled"}),
        json!({"order":"name","desc":false,"page":500}),
        json!({"query":"missing"}),
    ];
    let result = js(
        r#"
        const {catalogPage,catalogDefaults,pageSizes}=require('./web/admin/model.js')
        return [pageSizes,input.cases.map(options=>catalogPage(input.projects,{...catalogDefaults,...options})),input.projects[0]]
    "#,
        json!({"projects":projects,"cases":cases}),
    );
    assert_eq!(result[0], json!([5, 10, 20, 50]));
    for (i, count) in [5, 10, 20, 50, 1, 5, 5, 0].iter().enumerate() {
        assert_eq!(result[1][i]["items"].as_array().unwrap().len(), *count);
    }
    assert_eq!(result[1][1]["start"], 10);
    assert_eq!(result[1][4]["total"], 11);
    assert_eq!(result[1][5]["items"][0]["downloads"], 50);
    assert_eq!(result[1][6]["page"], 10);
    assert_eq!(result[1][6]["items"][0]["name"], "Sample 46");
    assert_eq!(result[2]["slug"], "client-1");
}
