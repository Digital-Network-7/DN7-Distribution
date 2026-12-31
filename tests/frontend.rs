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
    assert!(!SCRIPT.contains("GitHub Actions") && !SCRIPT.contains("secrets.DN7_DISTRIBUTION_KEY"));
    assert!(!SCRIPT.contains("GitHub 地址") && !SCRIPT.contains("s.github"));
}

#[test]
fn logout_confirmation_requires_the_matching_id_frame_and_never_confirms_for_the_user() {
    let output = js(
        r#"
        const {logoutReceipt} = require('./web/admin/identity.js')
        const origin='https://id.dn7.cn', request='u'.repeat(43), receipt='r'.repeat(43)
        const ticket={action:'logout', origin:'https://dist.dn7.cn', request,
          frame:origin+'/embed/logout?request='+request}
        const calls=[]
        global.window=new EventTarget()
        global.location={origin:ticket.origin}
        const source={postMessage:(msg,dest)=>calls.push([msg,dest])}
        let frame
        global.document={createElement(){return Object.assign(new EventTarget(),{contentWindow:source,
          remove(){this.removed=true}})}}
        const host={replaceChildren(el){frame=el;el.dispatchEvent(new Event('load'))}}
        function send(type, where=origin, who=source, key=request, result=receipt) {
          window.dispatchEvent(Object.assign(new Event('message'),{origin:where,source:who,data:{type,request:key,receipt:result,height:345}}))
        }
        const run=async kind=>{
          const ctl=new AbortController()
          const done=logoutReceipt(ticket,host,ctl.signal)
          send('dn7:complete')
          send('dn7:ready')
          send('dn7:complete','https://other.dn7.cn')
          send('dn7:complete',origin,{})
          send('dn7:complete',origin,source,'other')
          send('dn7:complete',origin,source,request,'bad')
          send('dn7:resize')
          if(kind==='abort')ctl.abort()
          else send('dn7:'+kind)
          const result=await done.catch(()=> 'failed')
          return [result,frame.removed,frame.src,frame.height]
        }
        const results=[]
        for(const kind of ['cancel','abort','denied','fallback','complete']) results.push(await run(kind))
        return {results,calls}
    "#,
        Value::Null,
    );
    for (i, expected) in [
        Value::Null,
        Value::Null,
        json!("failed"),
        json!("failed"),
        json!({"request":"u".repeat(43),"receipt":"r".repeat(43)}),
    ]
    .iter()
    .enumerate()
    {
        let row = &output["results"][i];
        assert_eq!(&row[0], expected);
        assert_eq!(row[1], true);
        assert_eq!(
            row[2],
            format!("https://id.dn7.cn/embed/logout?request={}", "u".repeat(43))
        );
        assert_eq!(row[3], "345");
        assert_eq!(
            output["calls"][i],
            json!([{"type":"dn7:init","request":"u".repeat(43)},"https://id.dn7.cn"])
        );
    }
    assert_eq!(output["calls"].as_array().unwrap().len(), 5);
}

#[test]
fn the_console_only_navigates_after_a_verified_logout_or_explicit_full_page_choice() {
    let controller = SCRIPT
        .split_once("const exitSheet = ")
        .unwrap()
        .1
        .split_once("api('/me').then")
        .unwrap()
        .0;
    let data = js(
        r#"
      async function attempt(mode) {
        const nodes={}, calls=[], navigations=[], errors=[]
        const $=s=>nodes[s]??={hidden:false,open:false,disabled:false,
          showModal(){this.open=true},close(){this.open=false},replaceChildren(){},focus(){}}
        let blocked=false
        const identity={debug:mode==='debug'}, watcher={stop(){}}, history={replaceState(){}}
        const location={replace:to=>navigations.push(to)}
        const resume=()=>{}, clearConsole=()=>{}, suspend=n=>errors.push(n), error=e=>errors.push(e.message)
        const api=async path=>{
          calls.push(path)
          if(mode==='debug')return {url:'/'}
          return (mode==='outside'||path==='/logout')?{url:'https://id.dn7.cn/logout/confirm?request=example'}:{}
        }
        const logoutReceipt=async()=>{
          if(mode==='cancel')return null
          if(mode==='unavailable')throw Error('unavailable')
          return {request:'ticket', receipt:'once'}
        }
        const fetch=async(path,opt)=>{
          calls.push([path,JSON.parse(opt.body),opt.method,opt.credentials,opt.redirect])
          return {status:mode==='failed'?401:204}
        }
        eval('const exitSheet = '+input)
        await $('#logout').onclick()
        const before=[...navigations], started=[...calls], visible=$('#logout-sheet').open
        if(visible&&!$('#logout-proceed').hidden)await $('#logout-proceed').onclick()
        return {before,started,visible,calls,navigations,errors}
      }
      return Promise.all(['cancel','outside','unavailable','debug','verified','failed'].map(attempt))
    "#,
        json!(controller),
    );
    for i in [0, 1, 2, 3, 5] {
        assert_eq!(data[i]["before"], json!([]));
    }
    assert_eq!(data[0]["visible"], false);
    assert_eq!(data[0]["calls"], json!(["/logout?mode=embed"]));
    for i in [1, 2] {
        assert_eq!(data[i]["visible"], true);
        assert_eq!(
            data[i]["navigations"],
            json!(["https://id.dn7.cn/logout/confirm?request=example"])
        );
    }
    assert_eq!(data[3]["started"], json!([]));
    assert_eq!(data[3]["calls"], json!(["/logout"]));
    assert_eq!(data[3]["navigations"], json!(["/"]));
    assert_eq!(
        data[4]["calls"],
        json!(["/logout?mode=embed",["/admin/oidc/logout/complete",
        {"request":"ticket","receipt":"once"},"POST","same-origin","error"]])
    );
    assert_eq!(data[4]["navigations"], json!(["/"]));
    assert!(!data[5]["errors"].as_array().unwrap().is_empty());
    assert_eq!(data[5]["navigations"], json!([]));
}

#[test]
fn docs_query_can_only_read_public_metadata_and_handles_unchanged_files() {
    let output = js(
        r#"
        const {publicQuery,queryMetadata}=require('./web/public/docs.js')
        const base={project:'test-app',channel:'latest',os:'linux',arch:'x86_64'}
        const paths=[publicQuery(base),publicQuery({...base,os:'',channel:'preview'}),
          publicQuery({project:'test-app',channel:'version',version:'v1.2+test',installed_sha256:'a'.repeat(64)})]
        const invalid=[{project:'../admin'},{project:'//host'},{project:'admin'},{project:'api'},
          {channel:'version',version:'../keys'},{channel:'latest.json?extra'},{installed_sha256:'bad'},
          {channel:'version',version:'latest'},{arch:'wrong&hidden=1'}].map(v=>publicQuery({...base,...v}))
        const calls=[]
        global.fetch=async(path,opts)=>{
          calls.push([path,opts.method,opts.credentials,opts.mode,opts.redirect])
          return {status:204, json:()=>{throw Error('must not parse a 204')}}
        }
        const same=await queryMetadata(base)
        const bad=await queryMetadata({project:'admin',channel:'latest'}).catch(()=>null)
        return {paths,invalid,calls,same,bad}
    "#,
        Value::Null,
    );
    assert_eq!(
        output["paths"],
        json!([
            "/test-app/latest.json?os=linux&arch=x86_64",
            "/test-app/preview.json?arch=x86_64",
            format!(
                "/test-app/v1.2%2Btest/manifest.json?installed_sha256={}",
                "a".repeat(64)
            )
        ])
    );
    assert_eq!(
        output["invalid"],
        json!([null, null, null, null, null, null, null, null, null])
    );
    assert_eq!(
        output["calls"],
        json!([[
            "/test-app/latest.json?os=linux&arch=x86_64",
            "GET",
            "omit",
            "same-origin",
            "error"
        ]])
    );
    assert_eq!(output["same"]["status"], 204);
    assert!(output["bad"].is_null());
}

#[test]
fn public_navigation_follows_only_browser_languages_and_preserves_the_brand() {
    let result = js(
        r#"
        function run(directory) {
          let navigator = {languages:['zh-CN']}
          const link = {}, brand = Object.freeze({textContent:'DN7'})
          const nav = {setAttribute(){},querySelector:s=>s.endsWith(' span') ? link : null}
          const control = {setAttribute(){},options:[],dataset:{i18n:'items'}}
          const nodes = {'header nav':nav,'.brand bdi':brand,'.tools input':control,
            '.tools select':control,'.tools button':control,'footer [data-count]':control}
          const document = {documentElement:{},getElementById:id=>id==='host' && directory ? {} : null,
            querySelector:s=>nodes[s]||null,querySelectorAll:()=>[]}
          const location = Object.freeze({host:'example.org',search:'?lang=sv',hash:'#lang=sv'})
          const listeners = []
          const window = {addEventListener(name,handler){if(name==='languagechange')listeners.push(handler)}}
          eval(input)
          const read = ()=>[link.textContent,nav.lang,nav.dir,document.documentElement.lang]
          const rows = [read()]
          for (const prefs of [{languages:['ja-JP']},{languages:['ar','zh-TW']},
              {language:'zh_HK'},{languages:['en-US','zh-CN']},{languages:['xx']},{},
              {get languages(){throw Error('blocked')}}]) {
            navigator=prefs
            listeners.forEach(fn=>fn())
            rows.push(read())
          }
          return rows
        }
        return [run(true),run(false)]
    "#,
        json!(DIRECTORY),
    );
    let expected = [
        ("API 文档", "下载站", "zh-Hans", "ltr", "zh-CN"),
        ("API ドキュメント", "ダウンロード", "ja", "ltr", "en"),
        ("وثائق API", "التنزيلات", "ar", "rtl", "zh-CN"),
        ("API 文件", "下載站", "zh-Hant", "ltr", "zh-CN"),
        ("API Docs", "Downloads", "en", "ltr", "en"),
    ];
    for i in 0..8 {
        let (docs, site, locale, dir, body) = expected[i.min(expected.len() - 1)];
        assert_eq!(result[0][i], json!([docs, locale, dir, locale]));
        assert_eq!(result[1][i], json!([site, locale, dir, body]));
    }
}

#[test]
fn guide_relabels_content_and_search_in_place_on_browser_language_change() {
    let result = js(
        r#"
        const module = undefined, listeners = []
        function addEventListener(name, fn) { if (name==='languagechange') listeners.push(fn) }
        const window = {addEventListener}, requestAnimationFrame = () => {}
        const navigator = {languages:['zh-CN']}
        const location = Object.freeze({origin:'https://example.org',hash:'',protocol:'https:'})
        const heading = {firstChild:{data:'API reference'},dataset:{zh:'API 文档'},
          get textContent(){return this.firstChild.data},hash:'#api'}
        const section = {id:'api',matches:()=>true,querySelector:()=>heading}
        const search = {value:'API'}, jump = {options:[],add(o){this.options.push(o)}}
        const results = {replaceChildren(){this.childElementCount=0},
          append(a){this.childElementCount++;this.label=a.textContent}}
        const form = {elements:{os:{add(){}},arch:{add(){}},channel:{value:'latest'},version:{}}}
        class Option { constructor(text,value){Object.assign(this,{text,value})} }
        class FormData { constructor(){return [['project','my-app'],['channel','latest']]} }
        const nodes = {'header nav':{setAttribute(){},querySelector:()=>({})},'#section-select':jump,
          '#doc-search':search,'#matches':results,'#explorer':form,'#request-path':{},'#response':{}}
        const document = {
          title:'API Docs · DN7',documentElement:{classList:{add(){}}},addEventListener,
          getElementById:id=>id==='api' ? section : null,createElement:()=>({}),
          querySelector:s=>nodes[s]||null,
          querySelectorAll:s=>['[data-zh]','.contents a'].includes(s) ? [heading] : []
        }
        for(const id of ['#result','#query','#copy-url','#version-field','[data-list=os]','[data-list=arch]']) nodes[id]={}
        eval(input[0])
        eval(input[1])
        nodes['#response'].textContent='existing query'
        search.oninput()
        const read=()=>[document.title,heading.textContent,jump.options[0].text,results.label]
        const rows=[read()]
        for(const tags of [['de-DE'],['zh-TW']]) {
          navigator.languages=tags
          listeners.forEach(fn=>fn())
          rows.push(read())
        }
        return [rows,nodes['#response'].textContent,nodes['#request-path'].textContent]
    "#,
        json!([
            DIRECTORY,
            include_str!(concat!(env!("OUT_DIR"), "/docs.js"))
        ]),
    );
    let zh = json!(["API 文档 · DN7", "API 文档", "API 文档", "API 文档"]);
    let en = json!([
        "API Docs · DN7",
        "API reference",
        "API reference",
        "API reference"
    ]);
    assert_eq!(result[0], json!([zh, en, zh]));
    assert_eq!(result[1], "existing query");
    assert_eq!(result[2], "https://example.org/my-app/latest.json");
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
        .split_once("  const host = document.getElementById")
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
        "location.search",
        "localStorage",
        "sessionStorage",
        "document.cookie",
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
