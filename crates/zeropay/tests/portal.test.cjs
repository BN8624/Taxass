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
  let requestData=wire("20260101","20260131");
  fields.inq_btn=el({click(){
    const xhr={done(cb){done=cb;return this;},fail(cb){fail=cb;return this;}};
    fire("ajaxSend",xhr,{url:"/query",data:requestData});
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

test("actual rows render for a new query and changing stores invalidates the result",()=>{
  const a=setup();a.run();a.freshRows();a.finish(true);assert.equal(a.result(),"ready");
  a.switchStore();assert.equal(a.result(),"pending");
});
