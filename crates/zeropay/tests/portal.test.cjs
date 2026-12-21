const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const code = fs.readFileSync(require("node:path").join(__dirname, "../src/portal.js"), "utf8");

function setup({manual=false}={}) {
  const fields = {}, listeners = {}, observers = [], handlers = {};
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
    for(const cb of handlers.click){cb(event);if(stop)break;}
    if(!stop)target.click();
    return !stop;
  }
  class Observer{constructor(cb){this.cb=cb;observers.push(this);}observe(){}disconnect(){}}
  const window={jQuery:jq,alert(){alerts++;}};window.top=window;
  vm.runInNewContext(code,{window,location:{origin:"https://www.zeropay.or.kr",pathname:"/UI_HP_002_03_01.act"},
    MANUAL_MODE:manual,CAPTURE_KEY:null,queueMicrotask,MutationObserver:Observer,document,URLSearchParams,URL,Event:class {},getComputedStyle:()=>({visibility:"visible"})});
  const portal=window.__zeroPayDesktop, bound={business:"A",store:"S"};
  const ask=(binding=bound)=>portal.query("2026-01-01","2026-01-31",binding);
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

test("first portal binding requires a trusted decision on the displayed live pair",()=>{
  const p=setup();
  assert.equal(p.confirm(),"pending"); assert.equal(p.confirm(),"pending");
  let [label,accept]=p.panel().children;
  assert.match(label.textContent,/alias/); assert.match(label.textContent,/\(A\).*\(S\)/);
  accept.onclick({isTrusted:false}); assert.equal(p.confirm(),"pending");
  p.fields.aflt_nm.options[0].value="T";p.fields.aflt_nm.value="T";
  accept.onclick({isTrusted:true}); assert.equal(p.confirm(),"pending");
  assert.match(label.textContent,/\(T\)/);
  accept.onclick({isTrusted:true}); p.fields.aflt_nm.options[0].value="S";p.fields.aflt_nm.value="S";
  assert.equal(p.confirm(),"pending");
  accept.onclick({isTrusted:true}); assert.deepEqual(JSON.parse(p.confirm().slice(6)),p.bound);
  assert.equal(p.panel(),null);assert.equal(p.downloads(),0);
  const c=setup();assert.equal(c.confirm(),"pending");c.panel().children[2].onclick({isTrusted:true});
  assert.equal(c.confirm(),"cancel");assert.equal(c.downloads(),0);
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
