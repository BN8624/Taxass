const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const code = fs.readFileSync(require("node:path").join(__dirname, "../src/portal.js"), "utf8");

function setup() {
  const fields = {}, listeners = {}, observers = [];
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
  const document={readyState:"complete",getElementById:k=>fields[k],addEventListener(){},querySelectorAll(){return []}};
  class Observer{constructor(cb){this.cb=cb;observers.push(this);}observe(){}disconnect(){}}
  const window={jQuery:jq};window.top=window;
  vm.runInNewContext(code,{window,location:{origin:"https://www.zeropay.or.kr",pathname:"/UI_HP_002_03_01.act"},
    MutationObserver:Observer,document,URLSearchParams,URL,Event:class {},getComputedStyle:()=>({visibility:"visible"})});
  return {run(){assert.equal(window.__zeroPayDesktop.query("2026-01-01","2026-01-31","가상매장"),"requested");},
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
