// The remote hub over real HTTP. See specs/remote-hub/contract.md.
const {test}=require('node:test');
const assert=require('node:assert/strict');
const crypto=require('node:crypto');
const fs=require('node:fs');
const net=require('node:net');
const os=require('node:os');
const path=require('node:path');
const {spawn}=require('node:child_process');
const {once}=require('node:events');

const root=path.resolve(__dirname,'../../..');
const binary=process.env.USAGESTAT_TEST_DAEMON||path.join(root,'target/debug/usagestatd'+(process.platform==='win32'?'.exe':''));
const delay=ms=>new Promise(resolve=>setTimeout(resolve,ms));
async function until(check){for(let i=0;i<150;i++){const value=await check();if(value)return value;await delay(100);}throw new Error('the daemon did not reach the expected state');}
const day=offset=>new Date(Date.now()-offset*86400000).toISOString().slice(0,10);

// Two named Claude sources and no plain one, with local logs for today.
const plugin=`globalThis.__usagestat_plugin={probe(ctx){
  const s=ctx.provider.settings;
  ctx.host.account.use(ctx.host.account.key([s.person,'fixture-org']),s.person);
  if(ctx.host.fs.exists(s.failFile))throw new Error('offline');
  const today=ctx.line.text({label:'Today',value:'$1'});today.estimated=true;
  return{plan:s.plan,lines:[ctx.line.progress({label:'Weekly',used:Number(s.used),limit:100,format:{kind:'percent'},resetsAt:'2099-01-01T00:00:00Z'}),today]};
}};`;

async function daemon(t,{bind='127.0.0.1'}={}){
  assert.ok(fs.existsSync(binary),'Build the daemon before running hub tests');
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'usagestat-hub-test-'));
  const at=(...names)=>path.join(dir,...names);
  for(const name of ['plugins/claude','config','data','claude/projects/app'])fs.mkdirSync(at(name),{recursive:true});
  fs.writeFileSync(at('plugins/claude/plugin.json'),JSON.stringify({id:'claude',name:'Claude',entry:'plugin.js',enabledByDefault:true,supportedModes:['api'],autoMode:'api'}));
  fs.writeFileSync(at('plugins/claude/plugin.js'),plugin);
  const source=(id,person,plan,used)=>`[[providers]]\nid = "claude"\ninstanceId = "${id}"\nenabled = true\nsource = "api"\n[providers.settings]\nperson = "${person}"\nplan = "${plan}"\nused = ${used}\nfailFile = ${JSON.stringify(at('fail'))}\n`;
  fs.writeFileSync(at('config.toml'),'refreshSec = 3600\n[sync]\nmachine = "fixture-hub"\n'+source('work','fixture-person-1','Max',42)+source('home','fixture-person-2','Pro',7));
  const usage={input_tokens:1000000,output_tokens:0,cache_read_input_tokens:0,cache_creation_input_tokens:0};
  fs.writeFileSync(at('claude/projects/app/session.jsonl'),JSON.stringify({type:'assistant',timestamp:day(0)+'T00:00:01Z',sessionId:'s',requestId:'r',message:{id:'m',model:'claude-haiku-5-5',usage}})+'\n');
  const allocate=net.createServer();allocate.listen(0,'127.0.0.1');await once(allocate,'listening');
  const port=allocate.address().port;await new Promise(resolve=>allocate.close(resolve));
  const base=`http://127.0.0.1:${port}`;let child;
  const start=async()=>{
    child=spawn(binary,['--bind',`${bind}:${port}`,'--config',at('config.toml'),'--plugin-dir',at('plugins')],{cwd:dir,stdio:['ignore','ignore','pipe'],
      env:{PATH:process.env.PATH,HOME:dir,USERPROFILE:dir,...(process.env.SystemRoot?{SystemRoot:process.env.SystemRoot}:{}),CLAUDE_CONFIG_DIR:at('claude'),USAGESTAT_CONFIG_DIR:at('config'),USAGESTAT_DATA_DIR:at('data')}});
    child.stderr.resume();
    await until(async()=>{try{return(await(await fetch(base+'/v1/usage')).json()).length===2;}catch{return false;}});
  };
  const stop=async()=>{if(child&&child.exitCode===null&&child.signalCode===null){const exited=once(child,'exit');child.kill('SIGTERM');await exited;}};
  t.after(async()=>{await stop();fs.rmSync(dir,{recursive:true,force:true});});
  const clients=entries=>fs.writeFileSync(at('config/hub-clients.json'),JSON.stringify({clients:Object.entries(entries).map(([token,[name,role]])=>
    ({name,role,addedAt:'2026-12-19T00:00:00Z',tokenHash:crypto.createHash('sha256').update(token).digest('hex')}))}),{mode:0o600});
  const raw=async text=>{const socket=net.connect(port,'127.0.0.1');let reply='';socket.on('data',chunk=>reply+=chunk);socket.on('error',()=>{});await once(socket,'connect');socket.write(text);await once(socket,'close');return reply;};
  const get=(route,token,options={})=>fetch(base+route,{...options,headers:{...(token?{Authorization:'Bearer '+token}:{}),...options.headers}});
  return {at,base,start,stop,clients,raw,get,port};
}

const READ='read-token-fixture',REPORT='report-token-fixture';

test('the hub serves its own usage to a read token and nothing to anyone else',{timeout:90000},async t=>{
  const d=await daemon(t);await d.start();
  const before=await(await d.get('/v1/usage')).text();
  let reply=await d.get('/v1/hub/snapshot',READ);
  assert.equal(reply.status,404);assert.deepEqual(await reply.json(),{error:'hub_disabled'});

  // Adding a client needs no restart.
  d.clients({[READ]:['laptop','read'],[REPORT]:['agent-1','report']});
  const document=await until(async()=>{const body=await(await d.get('/v1/hub/snapshot',READ)).json();return body.costs.claude?.totals.costKnown&&body;});
  assert.equal(document.schema,'usagestat.hub.v1');
  assert.equal(document.hub.name,'fixture-hub');
  assert.deepEqual(document.machines.map(m=>[m.id,m.hub,m.stale]),[['hub',true,false]]);
  assert.deepEqual(document.providers.map(p=>[p.providerId,p.displayName,p.snapshot.metrics[0].used]),[['claude','Claude (Max)',42],['claude','Claude (Pro)',7]]);
  for(const entry of document.providers){
    assert.match(entry.key,/^claude:a-[0-9a-f]{12}$/);
    assert.deepEqual(entry.snapshot.metrics.map(m=>m.label),['Weekly'],'one machine\'s Today line gives way to costs');
    assert.equal(entry.snapshot.state,'ready');
  }
  assert.doesNotMatch(JSON.stringify(document),/fixture-person|fixture-org/);

  // The same amounts as the daemon's own log report.
  const own=(await(await d.get('/v1/local-usage/claude/daily')).json()).daily;
  const costs=document.costs.claude.daily;
  assert.equal(costs.length,1);assert.equal(costs[0].date,day(0));
  assert.ok(costs[0].totalCost>0);
  assert.equal(costs[0].totalCost,own[0].costUsd);
  assert.equal(costs[0].totalTokens,own[0].totalTokens);

  const expect=async(promise,status,code)=>{const r=await promise;assert.equal(r.status,status,code);assert.deepEqual(await r.json(),{error:code});
    assert.equal(r.headers.get('cache-control'),'no-store');
    for(const name of r.headers.keys())assert.ok(!name.startsWith('access-control-'),name);};
  await expect(d.get('/v1/hub/snapshot'),401,'invalid_token');
  await expect(d.get('/v1/hub/snapshot',READ+'x'),401,'invalid_token');
  await expect(d.get('/v1/hub/snapshot',REPORT),403,'wrong_role');
  await expect(d.get('/v1/hub/snapshot',undefined,{method:'OPTIONS'}),401,'invalid_token');
  await expect(d.get('/v1/hub/other',READ),404,'not_found');
  await expect(d.get('/v1/hub/snapshot',READ,{method:'POST'}),405,'method_not_allowed');
  const twice=await d.raw(`GET /v1/hub/snapshot HTTP/1.1\r\nAuthorization: Bearer ${READ}\r\nAuthorization: Bearer ${READ}\r\n\r\n`);
  assert.match(twice,/^HTTP\/1.1 401/);
  const broken=await d.raw('GET /v1/hub/snapshot HTTP/1.1\r\nbroken header\r\n\r\n');
  assert.match(broken,/^HTTP\/1.1 400/);assert.doesNotMatch(broken,/access-control/i);

  // The open routes are the same with the hub on, and never name an account.
  assert.equal(await(await d.get('/v1/usage')).text(),before);
  const account=document.providers[0].key.split('a-')[1];
  assert.ok(!before.includes(account)&&!before.includes('estimated'));

  // A removed token stops at the next request.
  d.clients({[REPORT]:['agent-1','report']});
  await expect(d.get('/v1/hub/snapshot',READ),401,'invalid_token');
});

test('the hub keeps good limits while a provider fails, also across a restart',{timeout:90000},async t=>{
  const d=await daemon(t);d.clients({[READ]:['laptop','read']});await d.start();
  const used=async()=>(await(await d.get('/v1/hub/snapshot',READ)).json()).providers.map(p=>p.snapshot.metrics[0].used);
  const keys=async()=>(await(await d.get('/v1/hub/snapshot',READ)).json()).providers.map(p=>p.key);
  assert.deepEqual(await used(),[42,7]);const known=await keys();
  await until(()=>fs.existsSync(d.at('data/hub/hub.json')));
  fs.writeFileSync(d.at('fail'),'');await d.stop();await d.start();
  await until(async()=>(await(await d.get('/v1/usage')).json()).every(s=>s.source==='error'));
  assert.deepEqual(await used(),[42,7]);
  assert.deepEqual(await keys(),known);
});

test('a hub that listens beyond this computer stays off',{timeout:90000},async t=>{
  const d=await daemon(t,{bind:'0.0.0.0'});d.clients({[READ]:['laptop','read']});await d.start();
  assert.equal((await d.get('/v1/hub/snapshot',READ)).status,404);
});
