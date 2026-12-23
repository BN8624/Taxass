const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const code = fs.readFileSync(require("node:path").join(__dirname, "../src/portal.js"), "utf8");

function setup({manual=false,server}={}) {
  const fields = {}, listeners = {}, observers = [], handlers = {}, micro = [];
  let panel, alerts=0;
  let done, fail;
  function el(props={}) {return Object.assign({value:"",shown:true,getClientRects(){return this.shown?[1]:[]},dispatchEvent(){},querySelectorAll(){return []},contains(other){return this===other}}, props);}
  function fire(name,...args) { for (const [key,cb] of Object.entries(listeners)) if(key.split(".")[0]===name) cb({},...args); }
  const events={off(ns){for(const k of Object.keys(listeners)) if(k.endsWith(ns))delete listeners[k];return this;},
    one(k,cb){listeners[k]=cb;return this;},on(k,cb){listeners[k]=cb;return this;}};
  const jq=Object.assign(()=>events,{isReady:true,active:0});
  fields.biz_no=el({options:[{value:"A",innerText:"가상상사"}],value:"A"});
  fields.aflt_nm=el({options:[{value:"S",innerText:"가상매장"}],value:"S"});
  fields.str_dt=el();fields.end_dt=el();
  fields.divNoResultList=el({innerText:"조회된 내역이 없습니다"});
  fields.recResultList=el({parentElement:el()});
  fields.btnExcel=el();
  const wire=(from,to)=>"_JSON_="+encodeURIComponent(encodeURIComponent(JSON.stringify({STR_DT:from,END_DT:to,PAGE_NO:"1"})));
  let endpoint="/UI_HP_002_03_01.jct", downloads=0;
  fields.btnExcel.click=()=>downloads++;
  let requestData=wire("20260101","20260131");
  fields.inq_btn=el({click(){
    const xhr={done(cb){done=cb;return this;},fail(cb){fail=cb;return this;}};
    fire("ajaxSend",xhr,{url:endpoint,data:requestData});
  }});
  const document={readyState:"complete",getElementById:k=>fields[k],
    addEventListener(type,cb){(handlers[type] ||= []).push(cb);},querySelectorAll(){return [];},
    body:{append(el){panel=el;}},createElement(){return {style:{},append(...children){this.children=children;},remove(){panel=null;}};}};
  function click(id) {
    let stop=false; const target=fields[id];
    const event={isTrusted:true,target:{closest(selector){return selector==="#"+id?target:null;}},
      preventDefault(){stop=true;},stopImmediatePropagation(){stop=true;}};
    // 브라우저는 실제 클릭에서 처리기 하나가 끝날 때마다 microtask를 비운다.
    for(const cb of handlers.click){cb(event);while(micro.length)micro.shift()();if(stop)break;}
    if(!stop)target.click();
    return !stop;
  }
  class Observer{constructor(cb){this.cb=cb;observers.push(this);}observe(){}disconnect(){}}
  const window={jQuery:jq,alert(){alerts++;}};window.top=window;
  vm.runInNewContext(code,{window,location:{origin:"https://www.zeropay.or.kr",pathname:"/UI_HP_002_03_01.act"},
    MANUAL_MODE:manual,CAPTURE_KEY:null,queueMicrotask:cb=>micro.push(cb),setTimeout,MutationObserver:Observer,document,URLSearchParams,fetch:server,URL,Event:class {},getComputedStyle:()=>({visibility:"visible"})});
  const portal=window.__zeroPayDesktop, bound={business:"A",store:"S"};
  // 사용자가 기간을 넣고 조회를 누른 것과 같다.
  const ask=(binding=bound)=>{fields.str_dt.value="2026-01-01";fields.end_dt.value="2026-01-31";
    const state=portal.query("2026-01-01","2026-01-31",binding);if(state==="requested")fields.inq_btn.click();return state;};
  return {ask, portal, fields, bound, click, alerts:()=>alerts, panel:()=>panel,
    confirm:()=>portal.confirmStore("alias"), guard:()=>portal.manualGuard("2026-01-01","2026-01-31",bound), run(){assert.equal(ask(),"requested");},
    finish(success,reply={COMMON_HEAD:{ERROR:false},LIST:[],TOTAL_CNT:0}){if(success)done?.(reply);else fail?.();fire("ajaxStop");},
    switchStore(){fields.aflt_nm.value="different";},
    freshRows(){fields.divNoResultList.shown=false;fields.recResultList.querySelectorAll=()=>[{cells:[{},{}]}];
      for(const ob of observers) ob.cb([{type:"childList",target:fields.recResultList,addedNodes:[],removedNodes:[]}]);},
    staleRange(){requestData=wire("20251201","20251231");},
    otherEndpoint(){endpoint="/unrelated.jct";},
    nestedEndpoint(){endpoint="/portal/reports/UI_HP_002_03_01.jct";},
    save:()=>window.__zeroPayDesktop.save(), downloads:()=>downloads,
    result:()=>window.__zeroPayDesktop.result()
  };
}
test("failed new query leaves previous empty result unconfirmed",()=>{
  const p=setup();p.run();p.finish(false);assert.equal(p.result(),"pending");
});
test("an empty reply to this period's request confirms an unchanged no-data screen",()=>{
  const a=setup();a.run();a.finish(true);assert.equal(a.result(),"empty");
  const b=setup();b.staleRange();b.run();b.finish(true);assert.equal(b.result(),"pending");
  const c=setup();c.run();c.finish(true,{COMMON_HEAD:{ERROR:true},LIST:[]});assert.equal(c.result(),"pending");
  const d=setup();d.run();d.finish(true,{COMMON_HEAD:{ERROR:false},LIST:[{}],TOTAL_CNT:1});assert.equal(d.result(),"pending");
});

const nonempty={COMMON_HEAD:{ERROR:false},LIST:[{}],TOTAL_CNT:1};

test("actual rows render for a new query and changing stores invalidates the result",()=>{
  const a=setup();a.run();a.finish(true, nonempty);a.freshRows();assert.equal(a.result(),"ready");
  assert.equal(a.save(),"clicked");assert.equal(a.downloads(),1);
  a.switchStore();assert.equal(a.result(),"pending");
});

for (const [name, before, after] of [
  ["request failed", () => {}, p => p.finish(false)],
  ["wrong dates", p => p.staleRange(), p => p.finish(true, nonempty)],
  ["before response", () => {}, () => {}],
  ["unrelated endpoint with matching dates", p => p.otherEndpoint(), p => p.finish(true, nonempty)],
  ["empty response and stale rows", () => {}, p => p.finish(true)],
  ["invalid response", () => {}, p => p.finish(true, "not a result")],
  ["error response", () => {}, p => p.finish(true, {...nonempty,COMMON_HEAD:{ERROR:true}})],
]) {
  test(`redrawn rows do not enable download: ${name}`, () => {
    const p=setup();before(p);p.run();p.freshRows();after(p);
    assert.equal(p.result(),"pending");assert.equal(p.save(),"pending");assert.equal(p.downloads(),0);
  });
}
test("unrelated request with matching dates cannot certify an empty month",()=>{
  const p=setup();p.otherEndpoint();p.run();p.finish(true);assert.equal(p.result(),"pending");
});

test("a redraw before the response does not count as rendering the returned rows",()=>{
  const p=setup();p.run();p.freshRows();p.finish(true, nonempty);assert.equal(p.result(),"pending");
  p.freshRows();assert.equal(p.result(),"ready");
});

test("the report endpoint under a path prefix accepts a successful render",()=>{
  const p=setup();p.nestedEndpoint();p.run();p.finish(true, nonempty);p.freshRows();assert.equal(p.result(),"ready");
});

test("listing the selected portal keys never binds or queries; unique wrong keys cannot download",()=>{
  const p=setup();
  let queries=0;
  p.fields.inq_btn.click=()=>queries++;
  const candidate=JSON.parse(p.portal.currentStore());
  assert.equal(candidate.key.business,"A"); assert.equal(candidate.key.store,"S");
  for(const key of [null,{business:"other",store:"S"},{business:"A",store:"other"}]){
    assert.equal(p.ask(key),"store");
    assert.equal(p.save(),"pending");
  }
  assert.equal(queries,0); assert.equal(p.downloads(),0);
});
test("a confirmed portal pair survives a display alias but not a changed store",()=>{
  const p=setup(); p.fields.aflt_nm.options[0].innerText="alias";
  p.run(); p.finish(true,nonempty); p.freshRows();
  assert.equal(p.save(),"clicked");
  p.fields.aflt_nm.options[0].value="T"; p.fields.aflt_nm.value="T";
  assert.equal(p.ask(p.bound),"store");
  assert.equal(p.save(),"pending"); assert.equal(p.downloads(),1);
});

// 매장 목록을 물어본 뒤 고르는 창이 뜬 상태까지 간다.
async function asked(options={}) {
  const p=setup(options);
  assert.equal(p.confirm(),"pending");assert.equal(p.panel(),undefined);
  await new Promise(r=>setTimeout(r,5));return p;
}
test("the only business and store connect without asking",async()=>{
  const p=await asked({server:site().server});
  assert.deepEqual(JSON.parse(p.confirm().slice(6)),{business:"00000000000000",store:"S"});
  assert.equal(p.panel(),undefined);assert.equal(p.downloads(),0);
});
test("several businesses or stores, none, or an unreadable list are asked instead of guessed",async()=>{
  const ok={COMMON_HEAD:{ERROR:false}}, biz=n=>({BIZ_NO:"000000000"+n,SER_BIZ_NO:"0000"});
  for(const change of [
    {"01":{...ok,BIZNO_LIST:[biz(0),biz(1)]}}, {"01":{...ok,BIZNO_LIST:[]}}, {"01":{...ok}}, {"01":{status:500}},
    {"02":{...ok,AFLT_LIST:[{AFLT_MANAGEMENT_NO:"S"},{AFLT_MANAGEMENT_NO:"T"}]}}, {"02":{...ok,AFLT_LIST:[]}}, {"02":"<html></html>"},
  ]) { const p=await asked({server:site(change).server});assert.equal(p.confirm(),"choose");assert.ok(p.panel()); }
  const expired=await asked({server:site({"01":{COMMON_HEAD:{ERROR:true,CODE:"SESS_001"}}}).server});
  assert.equal(expired.confirm(),"login");assert.equal(expired.panel(),undefined);
});
test("first portal binding requires a trusted decision on the displayed live pair",async()=>{
  const p=await asked();
  assert.equal(p.confirm(),"choose"); assert.equal(p.confirm(),"choose");
  let [title,detail,accept]=p.panel().children;
  assert.equal(title.textContent,"이 매장이 alias이(가) 맞나요?"); assert.equal(detail.textContent,"사업자번호 가상상사\n매장 가상매장");
  accept.onclick({isTrusted:false}); assert.equal(p.confirm(),"choose");
  p.fields.aflt_nm.options[0].value="T";p.fields.aflt_nm.value="T";
  accept.onclick({isTrusted:true}); assert.equal(p.confirm(),"choose");
  accept.onclick({isTrusted:true}); p.fields.aflt_nm.options[0].value="S";p.fields.aflt_nm.value="S";
  assert.equal(p.confirm(),"choose");
  accept.onclick({isTrusted:true}); assert.deepEqual(JSON.parse(p.confirm().slice(6)),p.bound);
  assert.equal(p.panel(),null);assert.equal(p.downloads(),0);
  const c=await asked();assert.equal(c.confirm(),"choose");c.panel().children[3].onclick({isTrusted:true});
  assert.equal(c.confirm(),"cancel");assert.equal(c.downloads(),0);
});
test("several stores are never chosen in advance and equal names show their numbers",async()=>{
  const p=await asked(), all={value:"",innerText:"전체"}, shop=p.fields.aflt_nm.options[0];
  p.fields.biz_no.options.unshift(all);p.fields.biz_no.value="";
  p.fields.aflt_nm.options=[all,shop,{value:"T",innerText:shop.innerText}];p.fields.aflt_nm.value="";
  assert.equal(p.confirm(),"choose");assert.equal(p.fields.biz_no.value,"A");assert.equal(p.fields.aflt_nm.value,"");
  assert.match(p.panel().children[0].textContent,/골라 주세요/);assert.equal(p.panel().children[2].disabled,true);
  p.fields.aflt_nm.value="T";p.confirm();assert.match(p.panel().children[1].textContent,/\(T\)$/);assert.equal(p.panel().children[2].disabled,false);
});

// [ZERO-D02]
const BOUND={business:"00000000000000",store:"S"};
function site(change={}) {
  const sent=[], head={COMMON_HEAD:{ERROR:false,CODE:"",MESSAGE:""}};
  const replies={"01":{...head,BIZNO_LIST:[{BIZ_NO:"0000000000",SER_BIZ_NO:"0000"}]},"02":{...head,AFLT_LIST:[{AFLT_MANAGEMENT_NO:"S"}]},
    "03":{...head,TOTAL_CNT:"1",TOT_TRAN_AMT:"1000",LIST:[]},"06":{...head,LIST:[{TRAN_ID:"1",TRAN_AMT:"1000",MEMO:null,COMP_ADDR_DET:"가상 주소"}]},...change};
  const server=async(url,init)=>{
    const body=JSON.parse(decodeURIComponent(new URLSearchParams(init.body).get("_JSON_")));sent.push(body);
    const answer=replies[body.TRAN_DIV], value=typeof answer==="function"?answer(sent):answer;
    return {ok:value.status===undefined,status:value.status??200,text:async()=>typeof value==="string"?value:JSON.stringify(value)};
  };
  return {server,sent,head};
}
async function receive(change) {
  const s=site(change), p=setup({server:s.server});
  assert.equal(p.portal.reply(),"pending");
  assert.equal(p.portal.request("2026-01-01","2026-03-31",BOUND),"requested");
  await new Promise(r=>setTimeout(r,5));
  return {...s,p,value:p.portal.reply()};
}
test("the direct request asks only for lists, totals and rows of the bound store",async()=>{
  const {sent,value,p}=await receive();
  assert.deepEqual(sent.map(b=>b.TRAN_DIV),["01","02","03","06"]);
  for(const b of sent.slice(2)){
    assert.equal(b.STR_DT,"20260101");assert.equal(b.END_DT,"20260331");
    assert.equal(b.BIZ_NO,"0000000000");assert.equal(b.SER_BIZ_NO,"0000");assert.equal(b.AFLT_MANAGEMENT_NO,"S");
  }
  assert.deepEqual(JSON.parse(value.slice(6)),{from:"2026-01-01",to:"2026-03-31",...BOUND,businesses:["00000000000000"],stores:["S"],
    summary:{TOTAL_CNT:"1",TOT_TRAN_AMT:"1000"},rows:[{TRAN_ID:"1",TRAN_AMT:"1000",MEMO:null}]});
  assert.equal(p.downloads(),0);
});
test("a payment arriving between the two requests refreshes the totals once",async()=>{
  const {sent,value}=await receive({"03":sent=>({COMMON_HEAD:{ERROR:false},TOTAL_CNT:sent.length>3?"1":"0",TOT_TRAN_AMT:sent.length>3?"1000":"0"})});
  assert.deepEqual(sent.map(b=>b.TRAN_DIV),["01","02","03","06","03"]);
  assert.equal(JSON.parse(value.slice(6)).summary.TOTAL_CNT,"1");
});
test("a failed or expired direct request never looks like a reply",async()=>{
  const expired={COMMON_HEAD:{ERROR:true,CODE:"SESS_001",MESSAGE:"세션이 종료되었습니다."}};
  for(const division of ["01","02","03","06"]) assert.equal((await receive({[division]:expired})).value,"login");
  assert.match((await receive({"06":{COMMON_HEAD:{ERROR:true,MESSAGE:"가상 안내"}}})).value,/^failed:.*가상 안내/);
  assert.match((await receive({"06":{LIST:[]}})).value,/^failed:/);
  assert.match((await receive({"03":"<html></html>"})).value,/^failed:/);
  assert.match((await receive({"03":{status:500}})).value,/^failed:.*500/);
  assert.equal(JSON.parse((await receive({"06":{COMMON_HEAD:{ERROR:false},LIST:null}})).value.slice(6)).rows,null);
});
test("a late reply to the previous period is dropped",async()=>{
  let release;const gate=new Promise(r=>release=r), s=site();
  const p=setup({server:async(url,init)=>{if(init.body.includes("20260101"))await gate;return s.server(url,init);}});
  p.portal.request("2026-01-01","2026-03-31",BOUND);await new Promise(r=>setTimeout(r,5));
  p.portal.request("2026-04-01","2026-06-30",BOUND);await new Promise(r=>setTimeout(r,5));
  release();await new Promise(r=>setTimeout(r,5));
  assert.equal(JSON.parse(p.portal.reply().slice(6)).from,"2026-04-01");
});
test("manual export requires a fresh query for the confirmed portal pair and period",()=>{
  const p=setup({manual:true});
  assert.equal(p.click("btnExcel"),false); assert.equal(p.alerts(),1);
  assert.equal(p.guard(),"pending");
  p.fields.str_dt.value="2026-01-01"; p.fields.end_dt.value="2026-01-31";
  assert.equal(p.click("inq_btn"),true);p.finish(true,nonempty);p.freshRows();
  assert.equal(p.click("btnExcel"),false);assert.equal(p.downloads(),0);
  assert.equal(p.guard(),"manual-download");assert.equal(p.save(),"clicked");assert.equal(p.downloads(),1);
  p.switchStore();assert.equal(p.click("btnExcel"),false);assert.equal(p.guard(),"pending");
  assert.equal(p.click("inq_btn"),false);assert.equal(p.save(),"pending");assert.equal(p.downloads(),1);
});
