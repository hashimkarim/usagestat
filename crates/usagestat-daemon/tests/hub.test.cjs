// The remote hub over real HTTP. See specs/remote-hub/contract.md.
const {test}=require('node:test');
const assert=require('node:assert/strict');
const crypto=require('node:crypto');
const fs=require('node:fs');
const https=require('node:https');
const net=require('node:net');
const os=require('node:os');
const path=require('node:path');
const {spawn,spawnSync}=require('node:child_process');
const {once}=require('node:events');

const root=path.resolve(__dirname,'../../..');
const binary=process.env.USAGESTAT_TEST_DAEMON||path.join(root,'target/debug/usagestatd'+(process.platform==='win32'?'.exe':''));
const cli=process.env.USAGESTAT_TEST_CLI||path.join(root,'target/debug/usagestat'+(process.platform==='win32'?'.exe':''));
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

async function freePort(){const server=net.createServer();server.listen(0,'127.0.0.1');await once(server,'listening');
  const {port}=server.address();await new Promise(resolve=>server.close(resolve));return port;}
const hash=text=>crypto.createHash('sha256').update(text).digest('hex');
// A readable stand-in for a machine ID.
const machine=name=>hash(name).slice(0,32);

async function daemon(t,{bind='127.0.0.1',args=[],sources=[['work','fixture-person-1','Max',42],['home','fixture-person-2','Pro',7]]}={}){
  assert.ok(fs.existsSync(binary),'Build the daemon before running hub tests');
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'usagestat-hub-test-'));
  const at=(...names)=>path.join(dir,...names);
  for(const name of ['plugins/claude','config','data','claude/projects/app'])fs.mkdirSync(at(name),{recursive:true});
  fs.writeFileSync(at('plugins/claude/plugin.json'),JSON.stringify({id:'claude',name:'Claude',entry:'plugin.js',enabledByDefault:true,supportedModes:['api'],autoMode:'api'}));
  fs.writeFileSync(at('plugins/claude/plugin.js'),plugin);
  const hubPort=await freePort();
  const source=(id,person,plan,used)=>`[[providers]]\nid = "claude"\ninstanceId = "${id}"\nenabled = true\nsource = "api"\n[providers.settings]\nperson = "${person}"\nplan = "${plan}"\nused = ${used}\nfailFile = ${JSON.stringify(at('fail'))}\n`;
  fs.writeFileSync(at('config.toml'),'refreshSec = 3600\n[sync]\nmachine = "fixture-hub"\n[hub]\n'+`listen = "127.0.0.1:${hubPort}"\n`+sources.map(args=>source(...args)).join(''));
  const usage={input_tokens:1000000,output_tokens:0,cache_read_input_tokens:0,cache_creation_input_tokens:0};
  fs.writeFileSync(at('claude/projects/app/session.jsonl'),JSON.stringify({type:'assistant',timestamp:day(0)+'T00:00:01Z',sessionId:'s',requestId:'r',message:{id:'m',model:'claude-haiku-5-5',usage}})+'\n');
  const port=await freePort();
  const base=`http://127.0.0.1:${port}`;let child,log='';
  const env={PATH:process.env.PATH,HOME:dir,USERPROFILE:dir,...(process.env.SystemRoot?{SystemRoot:process.env.SystemRoot}:{}),HOSTNAME:'fixture-host',COMPUTERNAME:'fixture-host',
    CLAUDE_CONFIG_DIR:at('claude'),USAGESTAT_CONFIG_DIR:at('config'),USAGESTAT_DATA_DIR:at('data'),RUST_LOG:'debug'};
  const start=async()=>{
    child=spawn(binary,['--bind',`${bind}:${port}`,'--config',at('config.toml'),'--plugin-dir',at('plugins'),...args],{cwd:dir,stdio:['ignore','ignore','pipe'],env});
    child.stderr.on('data',chunk=>log+=chunk);
    await until(async()=>{try{return(await(await fetch(base+'/v1/usage')).json()).length===sources.length;}catch{return false;}});
  };
  const stop=async()=>{if(child&&child.exitCode===null&&child.signalCode===null){const exited=once(child,'exit');child.kill('SIGTERM');await exited;}};
  t.after(async()=>{await stop();fs.rmSync(dir,{recursive:true,force:true});});
  // paths::private_state_dir()
  const secret=name=>at(process.platform==='win32'?'data':'config',name);
  // Peers as if they had paired: {token: [name, ...access]}.
  const clients=entries=>fs.writeFileSync(secret('hub-clients.json'),JSON.stringify({peers:Object.entries(entries).map(([token,[name,...access]])=>
    ({id:machine(name),name,kind:'backend',access,addedAt:'2026-12-19T00:00:00Z',tokenHash:hash(token)})),codes:[]}),{mode:0o600});
  const connect=(hub,token,extra)=>fs.writeFileSync(secret('hub-connection.json'),JSON.stringify({hubId:hub.id(),hubName:'fixture-hub',pin:'0'.repeat(64),
    addresses:[{url:hub.base,trust:'ca'}],token,name:'agent-1',access:['read','report'],savedAt:new Date().toISOString(),...extra}),{mode:0o600});
  const id=()=>fs.readFileSync(at('data/machine-id'),'utf8').trim();
  const run=(args,input='')=>spawnSync(cli,['--config',at('config.toml'),'hub',...args],{encoding:'utf8',env,input,timeout:90000});
  const runLater=(args,input='')=>new Promise(resolve=>{const child=spawn(cli,['--config',at('config.toml'),'hub',...args],{env});let stdout='',stderr='';
    child.stdout.on('data',c=>stdout+=c);child.stderr.on('data',c=>stderr+=c);child.on('close',status=>resolve({status,stdout,stderr}));child.stdin.end(input);});
  const status=()=>{try{return JSON.parse(fs.readFileSync(at('data/hub-connection-status.json'),'utf8'));}catch{return{};}};
  const raw=async text=>{const socket=net.connect(port,'127.0.0.1');let reply='';socket.on('data',chunk=>reply+=chunk);socket.on('error',()=>{});await once(socket,'connect');socket.write(text);await once(socket,'close');return reply;};
  const get=(route,token,options={})=>fetch(base+route,{...options,headers:{...(token?{Authorization:'Bearer '+token}:{}),...options.headers}});
  return {at,secret,base,start,stop,clients,connect,status,raw,get,port,hubPort,id,run,runLater,log:()=>log};
}

const decode=text=>JSON.parse(Buffer.from(text.trim().replace(/^usagestat-pair:/,''),'base64url'));
// A request to the hub's own port from a client that accepts only this certificate.
const viaPort=(d,pin,method,route,{token,body}={})=>new Promise((resolve,reject)=>{
  const request=https.request({host:'127.0.0.1',port:d.hubPort,method,path:route,agent:false,rejectUnauthorized:false,
    headers:{...(token?{Authorization:'Bearer '+token}:{}),...(body?{'Content-Length':Buffer.byteLength(body)}:{})}},reply=>{let text='';
    assert.equal(hash(reply.socket.getPeerCertificate().raw),pin);
    reply.on('data',chunk=>text+=chunk);reply.on('end',()=>resolve({status:reply.statusCode,headers:reply.headers,body:text}));});
  request.on('error',reject);request.end(body);});
const portOpen=d=>new Promise(resolve=>{const socket=net.connect(d.hubPort,'127.0.0.1');socket.on('connect',()=>{socket.destroy();resolve(true);});socket.on('error',()=>resolve(false));});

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
  assert.deepEqual(document.hub,{id:d.id(),name:'fixture-hub',version:document.hub.version,addresses:[{url:`https://127.0.0.1:${d.hubPort}`,trust:'pin'}]});
  assert.deepEqual(document.machines.map(m=>[m.id,m.hub,m.stale]),[[d.id(),true,false]]);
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
  await expect(d.get('/v1/hub/snapshot',REPORT),403,'access_denied');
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
  await until(()=>fs.existsSync(d.at('data/hub',d.id()+'.json')));
  fs.writeFileSync(d.at('fail'),'');await d.stop();await d.start();
  await until(async()=>(await(await d.get('/v1/usage')).json()).every(s=>s.source==='error'));
  assert.deepEqual(await used(),[42,7]);
  assert.deepEqual(await keys(),known);
});

test('a main listener that others can reach never serves the hub itself',{timeout:90000},async t=>{
  const d=await daemon(t,{bind:'0.0.0.0'});d.clients({[READ]:['laptop','read']});await d.start();
  const reply=await d.get('/v1/hub/snapshot',READ);
  assert.equal(reply.status,404);assert.deepEqual(await reply.json(),{error:'hub_disabled'});
  // Its own port does not depend on that.
  const code=decode(d.run(['pair']).stdout);
  const own=await viaPort(d,code.pin,'GET','/v1/hub/snapshot',{token:READ});
  assert.equal(own.status,200);assert.equal(JSON.parse(own.body).hub.name,'fixture-hub');
});

test('an agent machine reports to the hub, which shows one account once and adds up costs',{timeout:120000},async t=>{
  const hub=await daemon(t,{sources:[['work','fixture-person-1','Max',42]]});
  const agent=await daemon(t,{sources:[['mine','fixture-person-1','Max',43],['other','fixture-person-3','Team',5]]});
  hub.clients({[READ]:['laptop','read'],[REPORT]:['agent-1','report']});
  await hub.start();await agent.start();
  const snapshot=async()=>(await hub.get('/v1/hub/snapshot',READ)).json();
  const alone=await until(async()=>{const d=await snapshot();return d.costs.claude?.totals.costKnown&&d;});

  agent.connect(hub,READ);
  await until(()=>/only view/.test(agent.status().lastError||''));
  assert.equal((await snapshot()).machines.length,1,'a read token cannot report');

  agent.connect(hub,REPORT);
  await until(()=>agent.status().lastSuccess);
  const both=await snapshot();
  assert.deepEqual(both.machines.map(m=>[m.id,m.name]),[[hub.id(),'fixture-hub'],[machine('agent-1'),'agent-1']]);
  assert.equal(both.providers.length,2);
  const shared=both.providers.find(p=>p.machines.length===2);
  assert.deepEqual(shared.machines,[hub.id(),machine('agent-1')]);
  assert.equal(shared.key,alone.providers[0].key);
  assert.equal(shared.snapshot.metrics[0].used,43,'the newest reading');
  assert.equal(both.costs.claude.totals.totalCost,2*alone.costs.claude.totals.totalCost);

  // Nothing private is stored on the hub, beyond what the provider displays.
  const stored=fs.readFileSync(hub.at('data/hub',machine('agent-1')+'.json'),'utf8');
  for(const secret of ['fixture-person','fixture-org',REPORT,agent.at(''),'session.jsonl','failFile'])assert.ok(!stored.includes(secret),secret);

  const put=(body,token=REPORT)=>hub.get('/v1/hub/report',token,{method:'PUT',body});
  const refused=async(reply,status,code)=>{const r=await reply;assert.equal(r.status,status);assert.deepEqual(await r.json(),{error:code});};
  await refused(put('{}'),400,'invalid_report');
  await refused(put('x'.repeat(1024*1024+1)),400,'invalid_report');
  await refused(put('x'.repeat(600000),'wrong'),401,'invalid_token');
  await refused(put('{}',READ),403,'access_denied');
  const old={schema:'usagestat.hub-report.v1',sequence:1,version:'x',readings:[],sources:[],later:'ignored'};
  await refused(put(JSON.stringify(old)),409,'old_report');
  assert.equal(fs.readFileSync(hub.at('data/hub',machine('agent-1')+'.json'),'utf8'),stored);

  // The hub remembers reports across a restart.
  await hub.stop();await hub.start();
  assert.equal((await snapshot()).machines.length,2);

  // Signing off keeps costs, removes readings and disables the token.
  agent.connect(hub,REPORT,{leaving:true});
  await until(()=>!fs.existsSync(agent.secret('hub-connection.json')));
  const left=await until(async()=>{const d=await snapshot();return d.providers.length===1&&d.costs.claude?.totals.costKnown&&d;});
  assert.equal(left.costs.claude.totals.totalCost,both.costs.claude.totals.totalCost);
  await refused(put(JSON.stringify({...old,sequence:Date.now()+1e6})),401,'invalid_token');

  hub.clients({[READ]:['laptop','read']});
  const removed=await snapshot();
  assert.deepEqual(removed.machines.map(m=>m.id),[hub.id()]);
  assert.equal(removed.costs.claude.totals.totalCost,alone.costs.claude.totals.totalCost);
  assert.ok(!fs.existsSync(hub.at('data/hub',machine('agent-1')+'.json')));
});

test('a client still sending a refused body gets the answer, not a reset',{timeout:90000},async t=>{
  const d=await daemon(t);await d.start();
  d.clients({[REPORT]:['agent-1','report']});
  await until(async()=>(await d.get('/v1/hub/snapshot',REPORT)).status===403);
  // Too large to accept: the hub answers before the body has arrived, and fetch stops at a reset.
  const reply=await d.get('/v1/hub/report',REPORT,{method:'PUT',body:'x'.repeat(3*1024*1024)});
  assert.equal(reply.status,400);
  assert.deepEqual(await reply.json(),{error:'invalid_report'});
});

test('a code joins one computer, whose usage then appears on the hub',{timeout:180000},async t=>{
  const hub=await daemon(t,{sources:[['work','fixture-person-1','Max',42]]});
  const agent=await daemon(t,{sources:[['other','fixture-person-3','Team',5]]});
  const stopped=hub.run(['pair']);
  assert.notEqual(stopped.status,0);assert.match(stopped.stderr,/daemon is not running/);assert.equal(stopped.stdout,'');
  await hub.start();await agent.start();
  assert.equal(await portOpen(hub),false,'closed before the first code');

  const made=hub.run(['pair','--name','office']);assert.equal(made.status,0,made.stderr);
  const text=made.stdout.trim(),code=decode(text);
  assert.deepEqual(code.addresses,[{url:`https://127.0.0.1:${hub.hubPort}`,trust:'pin'}]);
  // A pasted code may be broken into lines.
  const joined=await agent.runLater(['join'],text.slice(0,60)+'\n'+text.slice(60)+'\n');
  assert.equal(joined.status,0,joined.stderr);assert.match(joined.stdout,/Joined fixture-hub as office\./);
  assert.match(joined.stdout,/first report has arrived/);

  const connection=JSON.parse(fs.readFileSync(agent.secret('hub-connection.json'),'utf8'));
  const snapshot=async()=>JSON.parse((await viaPort(hub,code.pin,'GET','/v1/hub/snapshot',{token:connection.token})).body);
  const document=await snapshot();
  assert.deepEqual(document.machines.map(m=>[m.id,m.name,m.hub]),[[hub.id(),'fixture-hub',true],[agent.id(),'office',false]]);
  assert.equal(document.hub.id,connection.hubId);assert.equal(document.providers.length,2);

  // Nothing but the hub is behind its port.
  for(const route of ['/','/health','/v1/usage','/dashboard','/v1/settings','/v1/hubx','/v1/usage?/v1/hub/','/v1/hub/../usage']){
    const reply=await viaPort(hub,code.pin,'GET',route);
    assert.equal(reply.status,route.startsWith('/v1/hub/')?401:404,route);
    if(!route.startsWith('/v1/hub/'))assert.equal(reply.body,'',route);
    assert.ok(!Object.keys(reply.headers).some(name=>name.startsWith('access-control')),route);
  }

  // The same code again: this computer by mistake, then a stranger.
  const again=await agent.runLater(['join'],text+'\n');
  assert.notEqual(again.status,0);assert.match(again.stderr,/used already/);
  assert.match(hub.run(['status']).stdout,/Paired computers: 1[^]*Port: open/);
  assert.match(agent.run(['status']).stdout,new RegExp(`Joined: fixture-hub as office[^]*Address in use: https://127.0.0.1:${hub.hubPort}`));

  // Everything is the same after a restart.
  await hub.stop();await hub.start();await until(()=>portOpen(hub));
  assert.deepEqual((await snapshot()).machines.map(m=>m.id),[hub.id(),agent.id()]);

  // Secrets stay out of logs, messages and the hub's files.
  const files=fs.readFileSync(hub.secret('hub-clients.json'),'utf8');
  for(const output of [hub.log(),agent.log(),files,made.stderr,joined.stdout,joined.stderr,again.stderr])
    for(const [what,value] of Object.entries({secret:code.secret,token:connection.token,code:text.slice(15,75)}))assert.ok(!output.includes(value),what);

  const left=agent.run(['leave']);assert.match(left.stdout,/Left fixture-hub/);
  assert.equal((await viaPort(hub,code.pin,'GET','/v1/hub/snapshot',{token:connection.token})).status,401,'signed off');
  assert.equal(hub.run(['remove','office']).status,0);
  await until(async()=>!await portOpen(hub));
  await until(()=>!fs.existsSync(hub.at('data/hub',agent.id()+'.json')));
  assert.ok(fs.existsSync(hub.at('data/hub',hub.id()+'.json')),'the hub keeps its own');
});

test('a hub says why it refuses a computer, and only a good code uses the code up',{timeout:120000},async t=>{
  const d=await daemon(t);await d.start();
  const fixture=JSON.parse(fs.readFileSync(path.join(root,'specs/remote-hub/fixtures/pairing.json'),'utf8'));
  const made=d.run(['pair','--view-only']);assert.equal(made.status,0,made.stderr);const code=decode(made.stdout);
  const ask=body=>viaPort(d,code.pin,'POST','/v1/hub/pair',{body:typeof body==='string'?body:JSON.stringify(body)});
  const refused=async(reply,status,error)=>{const r=await reply;assert.deepEqual([r.status,JSON.parse(r.body)],[status,{error}]);
    assert.equal(r.headers['cache-control'],'no-store');assert.ok(!Object.keys(r.headers).some(n=>n.startsWith('access-control')));};
  const request={...fixture.request,secret:code.secret};
  for(const bad of ['{}','x'.repeat(5000),{...request,schema:'usagestat.hub-pair.v9'}])await refused(ask(bad),400,'invalid_pairing');
  await refused(ask(fixture.request),401,'invalid_code');
  await refused(ask({...request,access:['report']}),403,'access_denied');
  await refused(ask({...request,peer:{...request.peer,id:d.id()}}),409,'same_machine');
  await refused(viaPort(d,code.pin,'GET','/v1/hub/pair'),405,'method_not_allowed');

  // Four computers at once: one gets in. Asking again after a lost answer works.
  const racers=[1,2,3,4].map(n=>({...request,token:String(n).repeat(64),peer:{...request.peer,id:machine('racer'+n)}}));
  const replies=await Promise.all(racers.map(ask));
  assert.deepEqual(replies.map(r=>r.status).sort(),[200,409,409,409]);
  const won=replies.findIndex(r=>r.status===200),answer=JSON.parse(replies[won].body);
  assert.deepEqual(answer,{...fixture.answer,hub:{id:d.id(),name:'fixture-hub',version:answer.hub.version,addresses:code.addresses}});
  assert.equal((await ask(racers[won])).body,replies[won].body);
  assert.equal((await viaPort(d,code.pin,'GET','/v1/hub/snapshot',{token:racers[won].token})).status,200);
  await refused(viaPort(d,code.pin,'PUT','/v1/hub/report',{token:racers[won].token,body:'{}'}),403,'access_denied');

  // Old codes are known for a day. An expired one alone keeps the port closed.
  const file=JSON.parse(fs.readFileSync(d.secret('hub-clients.json'),'utf8'));
  const old=(secret,hours)=>({secretHash:hash(secret),expiresAt:new Date(Date.now()-hours*3600000).toISOString(),access:['read']});
  const [late,ancient]=['a'.repeat(32),'b'.repeat(32)];
  fs.writeFileSync(d.secret('hub-clients.json'),JSON.stringify({...file,codes:[...file.codes,old(late,1),old(ancient,25)]}),{mode:0o600});
  await refused(ask({...request,secret:late}),410,'code_expired');
  await refused(ask({...request,secret:ancient}),401,'invalid_code');

  // Guessing is slowed down, but never stops a computer with a good code.
  const next=decode(d.run(['pair']).stdout);
  let last;for(let i=0;i<11;i++)last=await ask(fixture.request);
  assert.deepEqual([last.status,JSON.parse(last.body)],[429,{error:'too_many_attempts'}]);
  assert.equal((await ask({...request,secret:next.secret,peer:{...request.peer,id:machine('late')}})).status,200);

  fs.writeFileSync(d.secret('hub-clients.json'),JSON.stringify({peers:[],codes:[old(late,1)]}),{mode:0o600});
  await until(async()=>!await portOpen(d));
  const proxied=await d.get('/v1/hub/pair',undefined,{method:'POST',body:JSON.stringify({...request,secret:late})});
  assert.equal(proxied.status,410,'a proxy still explains it');
});

test('the port stays closed, with a reason, when its settings or certificate are wrong',{timeout:120000},async t=>{
  const d=await daemon(t);await d.start();
  const first=d.run(['pair']);assert.equal(first.status,0,first.stderr);
  const config=fs.readFileSync(d.at('config.toml'),'utf8');
  fs.writeFileSync(d.at('config.toml'),config.replace(/listen = .*/,'listen = "everywhere"'));
  await until(async()=>!await portOpen(d));
  let pair=d.run(['pair']);assert.notEqual(pair.status,0);assert.match(pair.stderr,/`listen` under \[hub\]/);

  const taken=net.createServer();taken.listen(0,'127.0.0.1');await once(taken,'listening');t.after(()=>taken.close());
  fs.writeFileSync(d.at('config.toml'),config.replace(/listen = .*/,`listen = "127.0.0.1:${taken.address().port}"`));
  const before=fs.readFileSync(d.secret('hub-clients.json'),'utf8');
  pair=await d.runLater(['pair']);assert.notEqual(pair.status,0);assert.equal(pair.stdout,'');
  assert.match(pair.stderr,/cannot be opened/);
  assert.deepEqual(JSON.parse(fs.readFileSync(d.secret('hub-clients.json'),'utf8')),JSON.parse(before),'the code is withdrawn');

  // The config keeps its comments when an address is added.
  fs.writeFileSync(d.at('config.toml'),'# mine\n'+config);
  pair=d.run(['pair','--address','hub.example','--address','https://proxy.example/u/']);assert.equal(pair.status,0,pair.stderr);
  assert.deepEqual(decode(pair.stdout).addresses.slice(1),[{url:`https://hub.example:${d.hubPort}`,trust:'pin'},{url:'https://proxy.example/u',trust:'ca'}]);
  assert.match(fs.readFileSync(d.at('config.toml'),'utf8'),/^# mine\n[^]*addresses = \["hub.example", "https:\/\/proxy.example\/u\/"\]/);

  fs.writeFileSync(d.secret('hub-certificate.json'),'{"certificate":"eA==","key":"eA=="}');
  await until(async()=>!await portOpen(d));
  await until(()=>/is damaged/.test(d.run(['status']).stdout));
  assert.equal(fs.readFileSync(d.secret('hub-certificate.json'),'utf8'),'{"certificate":"eA==","key":"eA=="}','never replaced');
});
