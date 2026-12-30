"use strict";
const $ = id=>document.getElementById(id);
const escapeText=s=>String(s??'').replace(/[&<>"']/g,t=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[t]));
const shapes=JSON.parse('@ICONS@');
const ic=g=>'<i aria-hidden="true"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="'+(shapes[g]||shapes.app)+'"/></svg></i>';
const btn=(action,label,g='',style='',more='')=>`<button class="${style}" data-do="${action}" ${more}>${g?ic(g):''}${escapeText(label)}</button>`;
const iconButton=(action,g,title,disable=false)=>btn(action,'',g,'square flat',`title="${title}" aria-label="${title}" ${disable?'disabled':''}`);
const row=(title,detail,control,glyph='')=>`<div class="row">${glyph?ic(glyph):''}<div class="desc"><h3>${title}</h3>${detail?'<p>'+detail+'</p>':''}</div>${control}</div>`;
const group=html=>'<div class="group">'+html+'</div>';
const header=(title,desc,action='')=>`<div class="header"><div><h1${desc?'':' style="margin:0"'}>${title}</h1>${desc?'<p>'+desc+'</p>':''}</div>${action}</div>`;
const check=(key,v,title)=>`<input class="check" type="checkbox" role="switch" aria-label="${title}" data-bind="${key}" ${v?'checked':''}>`;
const select=(key,v,items,title='Choose an option')=>`<select data-bind="${key}" aria-label="${title}">${items.map(([k,t])=>`<option value="${escapeText(k)}" ${String(k)===String(v)?'selected':''}>${escapeText(t)}</option>`).join('')}</select>`;
const field=(key,v,hint='',extra='')=>`<input data-bind="${key}" aria-label="${escapeText(hint||key)}" autocomplete="off" spellcheck="false" value="${escapeText(v)}" placeholder="${escapeText(hint)}" ${extra}>`;
const range=(key,v,min,max,step,unit,title='',reverse=false)=>`<input aria-label="${title||key}" type="range" min="${min}" max="${max}" step="${step}" value="${reverse?100-v:v}" data-bind="${key}" data-reverse="${+reverse}" data-unit="${unit}"><output>${reverse?100-v:v}${unit}</output>`;
const rec=(key,label)=>btn("record:"+key,label||'Set shortcut','e765','record');
const tabs=[['appearance','Appearance','e790'],['band','Quick actions','e945'],['wheel','Radial menu','ecca'],['spiral','Radial animation','e72c'],['system','System tab','e9d9'],['keys','Shortcuts','e765'],['windows','Windows shortcuts','lock'],['exclusions','App exclusions','close'],['taskbar','Taskbar','e7f4'],['sections','Bar elements','e71d'],['start','Start menu','e8a9'],['conversations','Conversations','inbox'],['capture','OpenCapture','e722'],['language','Chinese input','e775']];
let config,original,defaults,choices,blockable=[],fills={},draft={},page='appearance',chosen={wheel:0,band:0,keys:0},revision=0,callNumber=0,pending=new Map(),dirty=false,recording='',library,appLoading=false;
const send=(op,arg={})=>new Promise((resolve,reject)=>{
    const id=++callNumber;pending.set(id,{resolve,reject});
    window.chrome.webview.postMessage({id,op,...arg});
});
window.chrome.webview.addEventListener("message",e=>{
    const m=e.data;
    if(m.event==='activated'){conversations.activate();return}
    if(m.event==='answer'){conversations.message(m);return}
    if(m.event==='models'){showModels(m);return}
    if(m.event==='changed'){
        if(dirty)status('These settings were changed elsewhere. Discard your changes to see the current ones.',true);
        else load().catch(problem);
        return
    }
    const t=pending.get(m.id);if(!t)return;pending.delete(m.id);if(m.error)t.reject(new Error(m.error));else t.resolve(m.value);
});
function status(s='',error=false){$('message').textContent=s;$('message').classList.toggle('error',error);}
function problem(e){status(e.message||String(e),true)}
window.addEventListener("error",e=>problem(e.error||e.message));
window.addEventListener("unhandledrejection",e=>problem(e.reason));
function changed(state=true){
    dirty=state;
    document.body.classList.toggle('keepFooter',state);
    window.chrome.webview.postMessage({op:'dirty',value:dirty});
    $('apply').disabled=$('undo').disabled=!dirty;
    status(dirty?'Unsaved changes':'');
}
function confirmation(title,detail,ok){
    $('question').textContent=title;$('detail').textContent=detail;$('yes').textContent=ok;
    return new Promise(resolve=>{
        const box=$('confirm');box.returnValue='';
        $('no').onclick=()=>box.close('no');$('yes').onclick=()=>box.close('yes');
        box.onclose=()=>resolve(box.returnValue==='yes');box.showModal();$('no').focus();
    });
}
function adopt(v){
    original=structuredClone(v);config=v;draft={};fills={};changed(false);
}
async function load(){
    const result=await send('load');choices=result.options;blockable=result.blockable;defaults=result.defaults;adopt(result.data);render();
}
function updateStyle(){
    const s=document.documentElement.style,p=config.prefs;
    s.setProperty('--opacity',p.opacity/100);s.setProperty('--edge',p.edge/100);
    s.setProperty('--zoom',p.scale/100);
    if($('demowave'))$('demowave').hidden=!p.bars;
}
function render(reset=false){
    if(!config)return;
    if(!$('nav').querySelector('[data-do="go:'+page+'"].on'))$('nav').innerHTML=tabs.map(([k,t,g])=>`<button title="${t}" data-do="go:${k}" class="${page===k?'on':''}" ${page===k?'aria-current="page"':''}>${ic(g)}<span>${t}</span></button>`).join('');
    const y=reset?0:$('scroll').scrollTop;
    document.body.classList.toggle('chatMode',page==='conversations');
    document.body.classList.toggle('motion',config.prefs.motion);
    if(page==='conversations')conversations.render();
    else if(page==='band'||page==='wheel'||page==='keys')actionsPage();
    else $('view').innerHTML=({appearance,system,taskbar,start,capture,language,exclusions,sections,spiral,windows:windowsKeys})[page]();
    if(page==='start'&&!localModels)discoverModels();
    $('scroll').scrollTop=y;
    updateStyle();
}
const pref=(key,title,desc='')=>row(title,desc,check('prefs.'+key,config.prefs[key],title));
const slider=(key,title,min,max,step,unit,desc='',reverse=false)=>row(title,desc,range('prefs.'+key,config.prefs[key],min,max,step,unit,title,reverse));
function appearance(){
    const p=config.prefs;
    return header('Appearance','',btn('resetLook','Reset appearance','e72c','flat'))+
    `<div class="stage"><div class="demo glassy"><div class="cover">${ic('e90b')}</div>Blue hour<div class="wave" id="demowave">${[7,16,10,19,11].map(n=>'<b style="height:'+n+'px"></b>').join('')}</div></div></div>`+
    group(slider('scale','Dynamic island size',75,160,5,'%')+slider('opacity','Glass transparency',8,90,1,'%','',true)+slider('edge','Edge highlights',0,100,1,'%')+slider('top','Distance from the top',0,100,1,' px','At zero, moving to the top centre opens LivePixel.'))+
    group(slider('closeDelay','Close after',0,1000,25,' ms','Delay after the pointer leaves.')+pref('motion','Spring animation')+pref('bars','Playing bars')+pref('previews','Notification previews','Show new notifications in the dynamic island for a moment.')+pref('codex','AI activity','Show what Codex and Claude are working on, without prompts.'));
}
const statItems=[['cpu','CPU','With its temperature and a graph'],['gpu','GPU','With its temperature and a graph'],['vram','VRAM','Memory of the graphics card'],['ram','RAM',''],['network','Network','Download and upload'],['disk','Storage','Space left on the Windows disk'],['activity','Disk activity',''],['battery','Battery',''],['uptime','Uptime','Time since Windows started']];
function system(){
    const p=config.prefs;
    return header('System tab','')+
    '<h2>Shown</h2>'+group(p.stats.map((k,i)=>{
        const [,name,detail]=statItems.find(item=>item[0]===k)||[k,k,''];
        return row(name,detail,`<div class="inline">${iconButton('statUp:'+i,'e70e','Move up',i===0)}${iconButton('statDown:'+i,'e70d','Move down',i===p.stats.length-1)}${iconButton('statRemove:'+i,'e74d','Remove')}</div>`)
    }).join('')||'<div class="empty">Add the stats you want to see.</div>')+
    (p.stats.length<statItems.length?'<h2>Available</h2>'+group(statItems.filter(([k])=>!p.stats.includes(k)).map(([k,name,detail])=>row(name,detail,btn('statAdd:'+k,'Add','e710','flat'))).join('')):'')+
    '<h2>Units</h2>'+group(row('Memory display','',select('percent',config.percent,[[false,'GB used'],[true,'Percentage']],'Memory display')));
}
function language(){
    const p=config.prefs;
    const entries=p.preferred.map(([input,text],i)=>`<div class="row">${field('prefs.preferred.'+i+'.0',input,'Pinyin or initials','maxlength="48"')}${ic('e72a')}${field('prefs.preferred.'+i+'.1',text,'First suggestion','maxlength="72"')}${iconButton('deleteWord:'+i,'e74d','Remove suggestion')}</div>`).join('');
    const chip=(k,name,text)=>{const on=p.mixedSounds.includes(k);return `<button class="key ${on?'on':''}" data-do="mix:${k}" aria-pressed="${on}"><kbd>${name}</kbd><span>${text}</span></button>`};
    return header('Chinese input','Type with the offline Pinyin dictionary. Win+Space stays free.',btn('go:exclusions','App exclusions','','flat'))+
      group(pref('pinyin','Switch languages with Caps Lock','Normal Caps Lock is disabled while this is on.')+
        pref('shiftSwitch','Shift alone switches to English for a moment','Press Shift again to go on in Chinese.')+
        row('Spelling','Double Pinyin takes two keys for each syllable.',select('prefs.doublePinyin',p.doublePinyin,[['','Full Pinyin'],['xiaohe','Double, Xiaohe 小鹤'],['ziranma','Double, Ziranma 自然码'],['microsoft','Double, Microsoft 微软'],['sogou','Double, Sogou 搜狗']],'Spelling'))+
        pref('traditional','Traditional characters','學習漢語 instead of 学习汉语.')+
        pref('chinesePunctuation','Chinese punctuation','Also with Shift: ？ ！ “ ” （ ） 《 》 —— ……. Numbers such as 3.14 keep their point.'))+
      '<h2>Suggestions</h2>'+group(
        pref('learnWords','Learn from what you choose','Your words and their order stay on this computer, readable by your Windows account only. Nothing is learned in password fields.')+
        row('Learned words','Your preferred suggestions below stay.',btn('forgetWords','Forget everything','e74d','flat'))+
        pref('nextWords','Suggest the next word','After each word, for some seconds. The number keys choose one.')+
        pref('symbols','Pictures and symbols','😊 beside 开心, → beside 箭头.'))+
      '<h2>The box</h2>'+group(
        row('Suggestions on a page','',range('prefs.choices',p.choices,3,9,1,''))+
        row('Size','',range('prefs.choicesScale',p.choicesScale,80,160,5,'%'))+
        pref('choicesList','One below the other'))+
      '<h2>Sounds you do not tell apart</h2><div class="card keys">'+[['z-zh','z = zh','资 知'],['c-ch','c = ch','词 吃'],['s-sh','s = sh','四 是'],['l-n','l = n','蓝 南'],['f-h','f = h','飞 灰'],['l-r','l = r','路 入'],['an-ang','an = ang','山 上'],['en-eng','en = eng','真 正'],['in-ing','in = ing','林 零']].map(c=>chip(...c)).join('')+'</div>'+
      `<div class="tools"><h2>Preferred suggestions</h2>${btn('addWord','Add suggestion','e710')}</div>`+
      group((entries||'<div class="empty">Add a Pinyin spelling or initials and the word you want first.</div>')+pref('matchPrefix','Suggest them while typing'))+
      '<h2>Keys</h2>'+group([
        ['Take the marked word','','Space'],['Take another word','A click works too.','1 – 9'],['Move the mark','','← →'],['Turn the page','Or scroll over the box.','↑ ↓ − ='],
        ['Separate syllables',"xi'an is 西安, not 先.","'"],['One character of the word','The first or the last.','[ ]'],['Never suggest this word again','','Delete'],
        ['Numbers, sums and dates','v123, v3*(4+5), v2026-12-30.','v'],['Date, time, weekday','','rq sj xq'],
        ['Keep the letters','Esc cancels.','Enter'],['One small English letter','Both Shift keys write a capital.','Shift + A']
      ].map(([a,b,k])=>row(a,b,`<kbd>${k}</kbd>`)).join(''));
}
function pins(section){
    if(!library){
        if(!appLoading){appLoading=true;send('apps').then(data=>{library=data;appLoading=false;if(['taskbar','start'].includes(page))render()}).catch(problem)}
        return '<p>Reading installed apps…</p>'
    }
    const list=pinList(section),max=section==='pinned'?18:6;
    const apps=[...library.pins,...library.apps];
    return `<div class="card"><div class="inline">${select('app', '',[['','Choose an installed app'],...apps.filter(([,path])=>!list.includes(path)).map(([label,path])=>[path,label])],'Apps')}${btn('addPin:'+section,'Add','e710','',list.length>=max?'disabled':'')}${btn('addPath:'+section,'Browse…','','',list.length>=max?'disabled':'')}</div>
    <div class="pins">${list.map((path,i)=>`<div class="pin">${ic('e8a9')}<span title="${escapeText(path)}">${escapeText(apps.find(v=>v[1]===path)?.[0]||basename(path))}</span>${iconButton('upPin:'+section+':'+i,'e70e','Move up',i===0)}${iconButton('downPin:'+section+':'+i,'e70d','Move down',i===list.length-1)}${iconButton('delPin:'+section+':'+i,'e74d','Remove')}</div>`).join('')}</div><div class="tools"><p>${list.length} of ${max}</p>${btn('defaultPins:'+section,'Use default apps','','flat')}</div></div>`;
}
const pinFlag=k=>k==='pinned'?'customPins':'customFavourites';
function pinList(k){
    const p=config.prefs;
    if(p[pinFlag(k)])return [...p[k]];
    return k==='pinned'?library.pins.map(v=>v[1]):pinList('pinned').slice(0,6)
}
function exclusions(){
    const types=[['radial','Radial menu'],['hotkeys','All global shortcuts'],['pinyin','Chinese input'],['bar','Taskbar shortcuts'],['pointer','Mouse on island and taskbar'],['all','All LivePixel shortcuts'],...config.keys.filter(v=>v[0]).map(v=>['key:'+v[0],v[0]])];
    const items=config.prefs.exclusions.map(([key,name],i)=>{
        const source=types.some(t=>t[0]===key)?types:[...types,[key,key.replace('key:','')]];
        return `<div class="row">${select('prefs.exclusions.'+i+'.0',key,source,'Shortcut')}${field('prefs.exclusions.'+i+'.1',name,'App.exe')}${iconButton('excludeFile:'+i,'e8b7','Choose application')}${iconButton('delExclude:'+i,'e74d','Remove rule')}</div>`
    }).join('');
    return header('App exclusions','',btn('addExclude','Add rule','e710'))+
        group(items||'<div class="empty">There are no app exclusions.</div>')+
        '<p>Choose an executable or enter its exact file name. A mouse shortcut passes through to the app, including both press and release.</p>';
}
// What Windows does with each key, so that nobody has to try them out.
const winNames={A:'Quick settings',B:'Focus the tray',C:'Copilot',D:'Show desktop',E:'File Explorer',F:'Feedback Hub',G:'Game Bar',H:'Voice typing',I:'Settings',J:'Focus tips',K:'Cast',M:'Minimise all',N:'Notifications',O:'Lock rotation',P:'Project',Q:'Search',R:'Run',S:'Search',T:'Cycle taskbar',U:'Accessibility',V:'Clipboard history',W:'Widgets',X:'Quick Link menu',Y:'Mixed reality',Z:'Snap layouts','1-9':'Taskbar apps',Tab:'Task View',Space:'Input language',Arrows:'Snap windows',Home:'Minimise others',Period:'Emoji panel',Comma:'Peek at desktop',Pause:'About this PC'};
function windowsKeys(){
    const p=config.prefs,on=p.blockShortcuts;
    return header('Windows shortcuts','')+
    group(pref('blockShortcuts','Disable default Windows shortcuts','Turns off the highlighted combinations while LivePixel is running.'))+
    `<div class="tools"><h2>Turn off</h2><div class="inline">${btn('blockAll','All','','flat',on?'':'disabled')}${btn('blockNone','None','','flat',on?'':'disabled')}</div></div>`+
    `<div class="card keys" ${on?'':'inert'}>${blockable.map(k=>{const sel=p.blockedKeys.includes(k);return `<button class="key ${sel?'on':''}" data-do="block:${k}" aria-pressed="${sel}"><kbd>Win + ${({Period:'.',Comma:',','1-9':'1–9'})[k]||k}</kbd><span>${winNames[k]}</span></button>`}).join('')}</div>`+
    '<p class="muted">Win+Q and Win+S open Search in LivePixel while its Start menu is on. Shortcuts you set up in LivePixel keep working. Windows does not let any program turn off Win+L or Ctrl+Alt+Del.</p>';
}
const barItems=[['disk','Disk'],['memory','Memory'],['cpu','CPU'],['gpu','GPU'],['network','Network activity'],['status','Status and clock'],['pill','Centre control'],['apps','Apps'],['tray','Pinned tray icons'],['show-desktop','Show desktop'],['wallpaper','Wallpaper']];
function sections(){
    const p=config.prefs;
    return header('Bar elements','')+
    group(row('Layout','',select('prefs.barLayout',p.barLayout,[['classic','Separate glass groups'],['compact','Weather, apps and clock']],'Taskbar layout'))+
    pref('actionCentre','Action centre','Open the quick controls with Win+A.')+pref('altTab','Window switcher','Use the floating Alt+Tab switcher.')+
    pref('floatingPanels','Floating panels')+pref('magnify','Magnify app icons on hover')+
    pref('notificationButton','Notification button')+
    pref('reserveSpace','Reserve space for the taskbar'))+
    '<h2>Visible groups</h2>'+group(p.elements.map((k,i)=>{
        const name=barItems.find(item=>item[0]===k)?.[1]||k;
        const fixed=['status','pill','apps'].includes(k);
        return row(name,'',`<div class="inline">${iconButton('elementUp:'+i,'e70e','Move left',i===0)}${iconButton('elementDown:'+i,'e70d','Move right',i===p.elements.length-1)}${iconButton('elementRemove:'+i,'e74d','Remove group',fixed)}</div>`)
    }).join('')+barItems.filter(([key])=>!p.elements.includes(key)).map(([key,label])=>row(label,'',btn('elementAdd:'+key,'Add','e710','flat'))).join(''))+
    '<h2>Optional features</h2>'+group(pref('barClipboard','Clipboard history','Turn on clipboard collection and the Win+V panel.')+pref('screenTime','Screen time','Track time spent in foreground apps on this computer.')+pref('barAi','Codex limits')+pref('barClaude','Claude limits'));
}
function taskbar(){
    return header('Taskbar','',btn('restore','Restore Windows taskbar','e7f4'))+
    group(pref('taskbar','Use LivePixel taskbar','Restore the Windows taskbar automatically when LivePixel closes.')+pref('hideFullscreen','Hide over fullscreen apps','Move to the bottom edge to reveal the bar.')+pref('weather','Local weather in °C','Uses your public IP with IPWho.is. Open-Meteo receives a rounded location.')+slider('barScale','Bar size',75,140,5,'%')+slider('barGap','Distance from the bottom',0,40,1,' px'))+
    '<h2>Pinned apps</h2>'+pins('pinned');
}
// @CHAT_JS@
let localModels=null,discovering=false;
function modelPicker(){
    const current=config.prefs.aiModel||'', names=localModels?.models||[];
    const options=[['','Automatic'],...names.map(name=>[name,name])];
    if(current&&!names.includes(current))options.push([current,current+(localModels?.models?' (unavailable)':'')]);
    let note=localModels?.error||(names.length?'Used in Start and Conversations. Refresh after installing another model in Ollama.':'No local chat models found. Install a model in Ollama, then refresh.');
    if(!current && names.length)note=names[0]+' answers questions and does what you ask Start to do. Refresh after installing a model in Ollama.';
    if(discovering||!localModels)note='Looking for installed models on this PC…';
    return row('Answer model',escapeText(note),'<div style="display:flex;gap:6px;align-items:center;max-width:52%">'+
        select('prefs.aiModel',current,options,'Answer model')+iconButton('refreshModels','e72c','Refresh models',discovering)+'</div>');
}
function showModels(result){
    discovering=false;localModels=result;
    if(page==='start'&&$('modelPicker'))$('modelPicker').innerHTML=modelPicker();
}
function discoverModels(){
    if(discovering)return;
    discovering=true;
    $('modelPicker').innerHTML=modelPicker();
    send('conversations',{action:'models'}).catch(e=>showModels({error:e.message}));
}
function start(){
    const p=config.prefs;
    return header('Start menu','')+
    group(pref('searchFirst','Search-first layout')+pref('winKey','Open with either Windows key','Win+Q and Win+S open it too.'))+
    '<h2>Answers</h2>'+group(pref('askAi','Answer when nothing matches','Start asks after 1.5 seconds. Press Enter to send now. Closing Start clears the view and keeps replies in Conversations.')+
    '<div id="modelPicker" style="display:contents">'+modelPicker()+'</div>'+
    pref('aiWeb','Live search','Search DuckDuckGo for short topics and read the pages it finds. Wikipedia helps out, and news comes from Google News. World headlines use BBC News. Weather uses Open-Meteo. Start shows a globe before a search. Type “web:” to look up a topic. Date and time always come from Windows.'))+
    '<h2>Favourite apps</h2>'+pins('favourites')+'<p class="muted">By default Start uses the first six pins.</p>';
}
function capture(){
    const o=config.oc;
    let result=header('OpenCapture','',btn('refreshOC','Refresh','e72c','flat'))+
    group(pref('importImages','Add screenshots to the shelf')+pref('importVideos','Add recordings to the shelf')+pref('shelfAlerts','Show an alert when media arrives'));
    if(!o)return result+group(row('OpenCapture is not answering','It is started again if it is stuck.',btn('startOC','Start OpenCapture','e768')));
    result+='<h2>Capture controls</h2>'+group(
        row('Capture screen','',rec('oc.capture',o.capture.label))+
        row('Recording mode','',rec('oc.recording',o.recording.label))+
        row('Recording availability','',select('oc.always',o.always,[[false,'After capture shortcut'],[true,'Always available']],'Recording availability'))+
        row('Start or stop recording','',rec('oc.stop',o.stop.label))+
        (o.sound===undefined?'':row('Sound in recordings','What the computer plays. The microphone is only used if you choose it.',select('oc.sound',o.sound,[[0,'No sound'],[1,'Computer sound'],[2,'Computer sound and microphone']],'Sound in recordings')))+
        ['zone','colour'].map((k,i)=>row(i?'Copy colour':'Capture zone','',`<div class="inline">${select('mouse.'+k,o[k].code.startsWith('M:')?o[k].code:'key',[['key','Keyboard'],['M:1048576','Left click'],['M:2097152','Right click'],['M:4194304','Middle click'],['M:8388608','Back'],['M:16777216','Forward']],'Input type')}${o[k].code.startsWith('K:')?rec('oc.'+k,o[k].label):''}</div>`)).join(''));
    result+='<h2>Review and appearance</h2>'+group(row('Review before saving','Off saves and copies each capture at once.',`<input class="check" type="checkbox" role="switch" aria-label="Review before saving" data-bind="ocReview" ${o.delay>0?'checked':''}>`)+(o.delay>0?row('Review time','Accepts the capture after this delay.',range('oc.delay',o.delay,1000,15000,500,' ms','Review duration')):'')+row('Glass transparency','',range('oc.opacity',o.opacity,8,85,1,'%','Glass transparency',true))+row('Edge highlights','',range('oc.edge',o.edge,0,100,1,'%','Edge highlights'))+row('Start OpenCapture at sign-in','',check('oc.startup',o.startup,'Start at sign-in'))+row('Shortcuts not responding?','Closes OpenCapture and starts it again. A recording is finished first.',btn('restartOC','Restart OpenCapture','e72c')));
    result+='<h2>Save folders</h2>'+group(['images','videos','text'].map((k,i)=>row(['Screenshots','Recordings','Copied text'][i],escapeText(o[k]),btn('folder:'+k,'Change…'))).join(''))+'<p>Changes apply to future captures. Existing files stay in place.</p>';
    return result;
}

const basename=s=>s.split(/[\\/]/).pop().replace(/\.(exe|lnk)$/i,'');
const builtins=()=>[...choices,['Recordings','\ue714','videos'],['Play/Pause','\ue103','keys:MediaPlayPause'],['Previous track','\ue892','keys:MediaPrev'],['Next track','\ue893','keys:MediaNext']];
function builtin(action){
    const list=builtins();
    return list.find(v=>v[2]===action)||list.find(v=>action==='open:'+v[2])||(action==='keys:Win+V'?list[2]:null);
}
function type(action){
    if(action.includes('|')||action.startsWith('wait:'))return 'macro';
    if(action.startsWith('fill:'))return 'fill';
    if(builtin(action))return 'builtin';
    if(action.startsWith('text:'))return 'text';
    if(action.startsWith('keys:'))return 'keys';
    return /^(open:)?https?:\/\//i.test(action)?'url':'open';
}
function caption([label,action]){
    return label||builtin(action)?.[0]||({fill:'Fill text field',keys:'Send keys',text:'Text snippet',macro:'Timed macro',open:basename(action.replace(/^open:/,'')),url:'Web link'})[type(action)]||'Choose action';
}
function glyph(action){
    return builtin(action)?.[1]||String.fromCharCode(parseInt(({fill:'e70f',keys:'e765',text:'e8c1',macro:'e917',open:'e8a9',url:'e774'})[type(action)]||'e71d',16));
}
function bandPoint(t){
    // Drawn shorter than it is: only the straight part in the middle gives way.
    const mirror=t>.5,d=(mirror?1-t:t)*(2*152+48*Math.PI+540);
    let x,y,angle=0;
    if(d<152){x=24;y=4+d}
    else if(d<152+24*Math.PI){const a=(d-152)/48;x=72-48*Math.cos(a);y=156+48*Math.sin(a);angle=-a*180/Math.PI;}
    else{x=72+(d-152-24*Math.PI)*312/540;y=204;angle=-90;}
    return [(mirror?456-x:x)*100/456,y*100/228,mirror?-angle:angle]
}
let ruler;
// Shorten by width, as the menu does, not by the number of letters.
function cut(text,width,size){
    ruler??=document.createElement('canvas').getContext('2d');
    ruler.font=`600 ${size}px "Segoe UI Variable Text","Segoe UI","Microsoft YaHei UI",sans-serif`;
    const fits=s=>ruler.measureText(s).width<=width;
    if(fits(text))return text;
    const letters=[...text];
    while(letters.length&&!fits(letters.join('').trimEnd()+'…'))letters.pop();
    return letters.join('').trimEnd()+'…';
}
// The radial menu itself, drawn from the numbers in wheel.rs: a 320 unit disc with a hub of 57.
function wheelDiagram(){
    const list=config.wheel,n=list.length,pick=chosen.wheel,step=2*Math.PI/n;
    const at=(r,a)=>[160+r*Math.cos(a),160+r*Math.sin(a)];
    const xy=p=>p.map(v=>v.toFixed(2)).join(' ');
    const slice=i=>{
        const mid=i*step-Math.PI/2,r=n>10?7:13,out=[],side=(radius,flip)=>{
            const half=step/2-Math.asin(4/radius),cut=r/radius;
            return flip?[mid+half,mid+half-cut,mid-half+cut,mid-half]:[mid-half,mid-half+cut,mid+half-cut,mid+half];
        };
        const o=side(152),h=side(64,true),to=(p,q)=>{const d=Math.hypot(q[0]-p[0],q[1]-p[1])||1,k=Math.min(r/d,.5);return [p[0]+(q[0]-p[0])*k,p[1]+(q[1]-p[1])*k]};
        const A=at(152,o[0]),B=at(152,o[3]),C=at(64,h[0]),D=at(64,h[3]),big=o[2]-o[1]>Math.PI?1:0;
        return `M${xy(at(152,o[1]))}A152 152 0 ${big} 1 ${xy(at(152,o[2]))}Q${xy(B)} ${xy(to(B,C))}L${xy(to(C,B))}Q${xy(C)} ${xy(at(64,h[1]))}A64 64 0 ${big} 0 ${xy(at(64,h[2]))}Q${xy(D)} ${xy(to(D,A))}L${xy(to(A,D))}Q${xy(A)} ${xy(at(152,o[1]))}Z`;
    };
    let out='';
    list.forEach((v,i)=>{
        const mid=i*step-Math.PI/2,[x,y]=at(106,mid),sel=i===pick,size=n>8?24.2:22,label=escapeText(caption(v)),g=glyph(v[1]).codePointAt(0).toString(16);
        const e=mid-step/2,[a,b]=at(75,e),[c,d]=at(136,e);
        out+=`<g class="slice ${sel?'sel':''}" role="button" tabindex="0" data-do="pick:${i}" aria-label="Slot ${i+1}, ${label}"><title>${i+1} · ${label}</title><path class="face" d="${slice(i)}"/>
        <svg x="${x-size/2}" y="${(n>8?y:y-9)-size/2}" width="${size}" height="${size}" viewBox="0 0 24 24"><path class="line" d="${shapes[g]||shapes.app}"/></svg>${n>8?'':`<text x="${x}" y="${y+17}">${escapeText(cut(caption(v),90,11))}</text>`}</g>${n>1?`<path class="gap" d="M${a} ${b}L${c} ${d}"/>`:''}`;
    });
    const name=escapeText(cut(caption(list[pick]),102,12));
    return `<div class="stage layout big"><div class="glassy wheel"><svg viewBox="0 0 320 320" aria-label="Radial menu">${out}<circle class="hub" cx="160" cy="160" r="57"/><text class="name" id="diagramLabel" x="160" y="157">${name}</text><text class="soft" x="160" y="175">Release</text></svg></div></div>`;
}
// The same menu, icons only, to try the settings out on.
function spiral(){
    const p=config.prefs,list=config.wheel,n=list.length;
    const spots=list.map((v,i)=>{
        const a=i*2*Math.PI/n-Math.PI/2,g=glyph(v[1]).codePointAt(0).toString(16);
        return `<g class="mover"><svg x="${160+106*Math.cos(a)-14}" y="${160+106*Math.sin(a)-14}" width="28" height="28" viewBox="0 0 24 24"><path class="line" d="${shapes[g]||shapes.app}"/></svg></g>`
    }).join('');
    const gaps=n>1?list.map((_,i)=>{const a=(i-.5)*2*Math.PI/n-Math.PI/2;return `<path class="gap" d="M${160+75*Math.cos(a)} ${160+75*Math.sin(a)}L${160+136*Math.cos(a)} ${160+136*Math.sin(a)}"/>`}).join(''):'';
    return header('Radial animation','',btn('resetSpiral','Reset animation','e72c','flat'))+
    `<div class="stage big" data-do="play" title="Play again"><div class="glassy wheel trial" id="trial"><svg viewBox="0 0 320 320" aria-hidden="true"><g id="gaps">${gaps}</g>${spots}<g id="hub"><circle class="hub" cx="160" cy="160" r="57"/><text class="name" x="160" y="164">Cancel</text></g></svg></div></div>`+
    group(pref('wheelMotion','Spiral out of the pointer',p.motion?'When off, the menu appears at once.':'Spring animation is off in Appearance, so the menu appears at once.')+row('Preview','<span id="lasts"></span>',btn('play','Play','e768')))+
    (p.wheelMotion?group(slider('wheelTurn','Turn',0,540,5,'°','At zero, the actions move straight outwards.')+
    row('Direction','',select('prefs.wheelReverse',p.wheelReverse,[[false,'Clockwise'],[true,'Anticlockwise']],'Direction'))+
    slider('wheelSpeed','Speed',50,200,5,'%')+slider('wheelBounce','Bounce',0,100,5,'%')+
    slider('wheelGap','Delay between actions',0,300,10,' ms','From the first action to the last.')):'')
}
// The way of a spring from 0 to 1, as in motion/src/lib.rs. The numbers below are those of spiral.rs.
function spring(w,z,t){
    if(t<=0)return 0;
    if(z>.999)return 1-(1+w*t)*Math.exp(-w*t);
    const d=w*Math.sqrt(1-z*z);
    return 1-Math.exp(-z*w*t)*(Math.cos(d*t)+z*w/d*Math.sin(d*t))
}
let playing=0;
function play(){
    cancelAnimationFrame(playing);
    const box=$('trial');if(!box)return;
    const p=config.prefs,movers=[...box.querySelectorAll('.mover')],n=movers.length,hub=$('hub'),gaps=$('gaps');
    const rest=()=>{box.style.transform='';for(const g of [...movers,hub,gaps]){g.removeAttribute('transform');g.style.opacity=''}};
    rest();
    $('lasts').textContent='';
    if(!p.wheelMotion||!p.motion)return;
    const k=p.wheelSpeed/100,b=p.wheelBounce/100,calm=b<=.5?1-.8*b:.7-.2*b,keep=z=>Math.min(1,Math.max(.45,z));
    const turn=p.wheelTurn*Math.PI/180*(p.wheelReverse?-1:1),gap=p.wheelGap/1000/k;
    const time=(.78+.08*Math.max(0,Math.abs(turn)/3.6-1))/k,begun=performance.now();
    $('lasts').textContent=`Takes ${(time+gap*(n-1)/n).toFixed(2)} seconds.`;
    const frame=now=>{
        if(!box.isConnected)return;
        const t=(now-begun)/1000;
        if(t>time+gap+.1){rest();return}
        box.style.transform=`scale(${.2+.8*spring(16.5*k,Math.min(1,Math.max(.62,calm+.06)),t)})`;
        movers.forEach((g,i)=>{
            const s=t-gap*i/n,a=i*2*Math.PI/n-Math.PI/2,far=106*spring(15.5*k,keep(calm),s),r=a-turn*(1-spring(10.5*k,1,s));
            const size=.15+.85*spring(15.5*k,keep(calm),s);
            g.setAttribute('transform',`translate(${160+far*Math.cos(r)} ${160+far*Math.sin(r)}) scale(${size}) translate(${-160-106*Math.cos(a)} ${-160-106*Math.sin(a)})`);
            g.style.opacity=Math.min(1,Math.max(0,s*k/.11))
        });
        hub.setAttribute('transform',`translate(160 160) scale(${.25+.75*spring(18*k,keep(1-1.25*(1-calm)),t)}) translate(-160 -160)`);
        const late=t-.17/k;
        gaps.setAttribute('transform',`rotate(${-Math.max(-180,Math.min(180,21*turn))*(1-spring(15*k,keep(calm+.18),late))} 160 160)`);
        gaps.style.opacity=Math.min(1,Math.max(0,late*k/.22));
        playing=requestAnimationFrame(frame)
    };
    playing=requestAnimationFrame(frame)
}
function diagram(){    if(page==='wheel')return wheelDiagram();
    const list=config[page],n=list.length,i=chosen[page],circle=page==='wheel';
    const place=(t,d=34.5)=>circle?[50+d*Math.sin(2*Math.PI*t),50-d*Math.cos(2*Math.PI*t),360*t-90]:bandPoint(t);
    const rule=list.map((_,j)=>{
        if(!j&&!circle||n===1)return '';
        const [x,y,a]=place((circle?j-.5:j)/n,34.3);
        return `<div class="rule" style="left:${x}%;top:${y}%;transform:translate(-50%,-50%) rotate(${a}deg);width:${circle?'20%':'4.5%'}"></div>`
    }).join('');
    const spots=list.map((v,j)=>{
        const [x,y,a]=place((j+(circle?0:.5))/n);
        const label=escapeText(caption(v));
        return `<button class="spot ${i===j?'sel':''} ${!circle&&a===0?'side':''}" data-do="pick:${j}" title="${j+1} · ${label}" aria-label="Slot ${j+1}, ${label}" style="left:${x}%;top:${y}%;${!circle&&n>16?'width:21px;min-height:21px':''}">${ic(glyph(v[1]).codePointAt(0).toString(16))}</button>`
    }).join('');
    return `<div class="stage layout"><div class="glassy ${circle?'round':'rim'}"><div class="centre glassy"><strong id="diagramLabel">${circle?i+1:escapeText(caption(list[i]))}</strong><span>${circle?'Slot':'Quick action '+(i+1)}</span></div>${rule}${spots}</div></div>`;
}
const categories=[['builtin','Built-in action'],['fill','Fill text field'],['open','App, file or folder'],['url','Web link'],['keys','Key combination'],['text','Type text immediately'],['macro','Timed macro']];
function steps(action){
    const list=action.split('|').map(s=>s.trim());
    return list.map((v,j)=>{
        const k=v.split(':')[0],target=v.slice(k.length+1);
        return `<div class="step"><div class="inline">${select('stepType.'+j,k,[['open','Open'],['keys','Send keys'],['wait','Wait (ms)'],['text','Type text'],['captures','Screenshots'],['videos','Recordings']],'Step '+(j+1))}${iconButton('delStep:'+j,'e74d','Remove step',list.length<=2)}</div><div class="inline">${['captures','videos'].includes(k)?'':field('step.'+j,target,k==='wait'?'Milliseconds':k==='keys'?'Ctrl+Shift+F':'Value')}${k==='open'?iconButton('stepBrowse:'+j,'e8b7','Browse'):''}</div></div>`;
    }).join('')+btn('addStep','Add step','e710','flat')+'<p class="hint">Steps run in order. A delay can last up to 60 seconds. Text steps are stored as plain text.</p>'
}
function actionEditor(){
    const list=config[page],i=chosen[page],v=list[i],global=page==='keys';
    if(!v)return '<div class="editor"><h2>No shortcuts yet</h2><p>Add a shortcut to run an action from any app.</p><br>'+btn('add','Add shortcut','e710','primary')+'</div>';
    const [name,action]=v,k=draft[page+i]||type(action);
    const title=global?'Global shortcut':page==='band'?'Quick action':'Radial action';
    let out=`<div class="editor"><div class="tools"><div class="prefix"><h2>${title} ${i+1}</h2></div><div class="inline">${iconButton('move:-1','e70e','Move earlier',i===0)}${iconButton('move:1','e70d','Move later',i===list.length-1)}</div></div>`+
        (global?`<label>Global shortcut</label><div class="inline">${field('slotName',name,'Ctrl+Alt+A') + btn('record:slotName','Record')}</div>`:`<label>Display name</label>${field('slotName',name,caption(['',action]),'maxlength="56"')}`)+
        '<label>Action</label>'+select('slotType',k,categories,'Action type');
    const target=action.replace(/^open:/,'');
    if(k==='builtin')out+='<label>Choose a command</label>'+select('builtin',builtin(action)?.[2]||'spotify:',builtins().map(([label,_,id])=>[id,label]),'Built-in action');
    if(k==='fill'){
        out+='<label>Reusable text</label><textarea autocomplete="off" spellcheck="false" maxlength="8192" id="secret" aria-label="Reusable text" placeholder="Leave empty to ask on first use" disabled></textarea><p class="hint">Windows protects saved text for this account. It inserts at the caret or replaces the selection. Esc or right-click cancels.</p>';
        if(!(action in fills))send('read',{action}).then(value=>{
            if($('secret')&&config[page]?.[chosen[page]]?.[1]===action){$('secret').value=value;$('secret').disabled=false;}
        }).catch(problem);
    }
    if(k==='open')out+='<label>Launch target</label>'+field('target',target,'Choose an app, file or folder')+'<div class="inline" style="margin-top:8px">'+btn('browse','App or file','e8a5')+btn('folderAction','Folder','e8b7')+'</div>';
    if(k==='url')out+='<label>Web address</label>'+field('target',target,'https://example.com');
    if(k==='keys')out+='<label>Send keys</label><div class="inline">'+field('combo',action.slice(5),'Ctrl+Shift+Esc')+btn('record:combo','Record')+'</div>';
    if(k==='text')out+='<label>Text to type</label>'+field('snippet',action.slice(5),'Text')+'<p class="hint">Types immediately. Stored as plain text. Use Fill text field to protect saved text.</p>';
    if(k==='macro')out+='<label>Steps</label>'+steps(action);
    return out+'<div class="bottomline">'+btn('remove','Remove','e74d','flat danger',!global&&list.length===1?'disabled':'')+btn('revertSlot','Revert slot','','flat',!original[page][i]?'disabled':'')+'</div></div>';
}
function actionsPage(){
    const list=config[page],n=list.length,global=page==='keys';
    chosen[page]=Math.max(0,Math.min(chosen[page],n-1));
    const [title,description,max]=({band:['Quick actions','',20],wheel:['Radial menu','Hold the trigger, point, then release. Return to the centre to cancel.',16],keys:['Keyboard shortcuts','',99]})[page];
    let out=header(title,description,btn('add',global?'Add shortcut':'Add action','e710','',n>=max?'disabled':''));
    if(page==='wheel'){
        const trigger=config.trigger,mode=['xbutton1','xbutton2','off'].find(t=>t===trigger.toLowerCase())||'custom';
        out+=group(row('Hold to open','',`<div class="inline">${select('trigger',mode,[['xbutton2','Mouse forward'],['xbutton1','Mouse back'],['custom','Keyboard'],['off','Off']],'Radial trigger')}${mode==='custom'?rec('triggerKey',trigger):''}</div>`))
    }
    if(page==='wheel')out+=group(slider('wheelScale','Menu size',75,160,5,'%')+row('Opening animation','',btn('go:spiral','Customise'))+row('Disable in apps','The mouse button keeps its usual function there.',btn('go:exclusions','App exclusions')));
    const rows=list.map((v,i)=>`<button class="slot ${i===chosen[page]?'on':''}" data-do="pick:${i}"><span class="num">${i+1}</span>${ic(glyph(v[1]).codePointAt(0).toString(16))}<span class="label">${escapeText(caption(v))}</span>${ic('e76c')}</button>`).join('');
    let old=document.querySelector('.slotlist')?.scrollTop||0;
    $('view').innerHTML=out+`<div class="split"><div>${global?'':diagram()}<div class="card slotlist" style="${global?'max-height:450px':''}">${rows||'<div class="empty">No global shortcuts</div>'}</div></div>${actionEditor()}</div>`;
    const box=document.querySelector('.slotlist');
    box.scrollTop=old;
    const el=box.querySelector('.on');
    if(el){const r=el.getBoundingClientRect(),b=box.getBoundingClientRect();if(r.top<b.top)box.scrollTop+=r.top-b.top-4;else if(r.bottom>b.bottom)box.scrollTop+=r.bottom-b.bottom+4;}
    const key=list[chosen[page]]?.[1];
    if($('secret')&&Object.hasOwn(fills,key)){$('secret').disabled=false;$('secret').value=fills[key]}
}
function bind(path,value){
    const parts=path.split('.');let obj=config;
    for(const k of parts.slice(0,-1))obj=obj[k];
    const key=parts.at(-1),old=obj[key];
    obj[key]=typeof old==='boolean'?value===true||value==='true':typeof old==='number'?Number(value):value
}
function slot(){return config[page][chosen[page]]}
function setTarget(target){
    const a=slot(),old=caption(['',a[1]]),name=caption(['',target]);
    if(page==='wheel'&&(!a[0]||a[0]===old||a[0]==='New action'))a[0]=name;
    a[1]=target;changed()
}
function revise(e){
    const el=e.target, key=el.dataset.bind;
    if(el.id==='secret'){fills[slot()[1]]=el.value;changed();return}
    if(!key||key==='app')return;
    if(el.tagName==='SELECT'&&e.type==='input'||el.tagName!=='SELECT'&&e.type==='change')return;
    let value=el.type==='checkbox'?el.checked:el.value;
    if(el.type==='range'){
        el.nextElementSibling.textContent=value+el.dataset.unit;
        if(el.dataset.reverse==='1')value=100-Number(value)
    }
    let draw=false;
    if(key==='slotName'){
        slot()[0]=value;const n=document.querySelector('.slot.on .label');if(n)n.textContent=caption(slot());
        if($('diagramLabel'))$('diagramLabel').textContent=caption(slot())
    }
    else if(key==='slotType'){
        const id=Array.from(crypto.getRandomValues(new Uint32Array(3)),n=>n.toString(16)).join('-');
        draft[page+chosen[page]]=value;
        setTarget(({builtin:'spotify:',fill:'fill:'+id,open:'open:',url:'open:https://',keys:'keys:',text:'text:',macro:'open:calc.exe | wait:400'})[value]);draw=true;
    }
    else if(key==='target')setTarget('open:'+value);
    else if(key==='snippet')setTarget('text:'+value);
    else if(key==='combo')setTarget('keys:'+value);
    else if(key==='builtin'){setTarget(value);draw=true}
    else if(key==='ocReview'){config.oc.delay=value?2000:0;draw=true}
    else if(key==='trigger'){config.trigger=({xbutton1:'XButton1',xbutton2:'XButton2',off:'off',custom:'Ctrl+Space'})[value];draw=true}
    else if(key.startsWith('mouse.')){
        const k=key.split('.')[1];
        config.oc[k]=value==='key'?{code:'K:0:32',label:'Space'}:{code:value,label:el.selectedOptions[0].textContent};
        draw=true
    }
    else if(key.startsWith('step')){
        const n=+key.split('.')[1],a=slot()[1].split('|').map(s=>s.trim());
        if(key.startsWith('stepType')){a[n]=({keys:'keys:',wait:'wait:500',text:'text:',open:'open:',captures:'captures',videos:'videos'})[value];draw=true;}
        else a[n]=a[n].split(':')[0]+':'+value.replace(/\|/g,'');
        setTarget(a.join(' | '))
    }
    else{
        if(key.startsWith('prefs.preferred.')&&key.endsWith('.0')){value=value.toLowerCase().replace(/[^a-z]/g,'');el.value=value}
        bind(key,value)
    }
    changed();if(draw||key==='prefs.blockShortcuts'||key==='prefs.wheelMotion')render();else updateStyle();
    if(page==='spiral')play();
}

function captureKeys(e){
    if(!$('record').open)return;
    e.preventDefault();e.stopPropagation();
    if(e.key==='Escape'){$('record').close();return}
    const parts=[e.ctrlKey?'Ctrl':'',e.altKey?'Alt':'',e.shiftKey?'Shift':'',e.metaKey?'Win':''].filter(Boolean);
    const name=({Control:'',Shift:'',Alt:'',Meta:'',' ':'Space',ArrowUp:'Up',ArrowRight:'Right',ArrowLeft:'Left',ArrowDown:'Down',PageUp:'PgUp',PageDown:'PgDn'})[e.key]??(e.code.startsWith('Key')?e.code.slice(3):e.code.startsWith('Digit')?e.code.slice(5):e.key);
    if(name)parts.push(name);
    const label=parts.join('+');
    $('recordValue').textContent=label||'Waiting for keys…';
    if(!name||e.repeat)return;
    if(recording.startsWith('oc.')){
        if(e.metaKey){$('recordValue').textContent='Choose Ctrl, Alt or Shift.';return}
        const mods=(e.shiftKey?65536:0)+(e.ctrlKey?131072:0)+(e.altKey?262144:0);
        config.oc[recording.split('.')[1]]={code:'K:'+mods+':'+e.keyCode,label};
    }else if(recording==='slotName')slot()[0]=label;
    else if(recording==='combo')setTarget('keys:'+label);
    else config.trigger=label;
    $('record').close();changed();render()
}
function reorder(a,i,j){if(i!==j&&j>=0&&j<a.length){const v=a.splice(i,1)[0];a.splice(j,0,v)}}
function valid(){
    for(const section of ['band','wheel','keys']){
        for(const [i,v] of config[section].entries()){
            const a=v[1],mode=draft[section+i]||type(a);
            if(mode==='url'&&!/^https?:\/\/[^/\s]+/i.test(a.replace(/^open:/,'')))throw new Error('Enter a full web address in slot '+(i+1)+'.');
            if(mode==='text'&&a.includes('|'))throw new Error('Use Fill text field for text containing a vertical bar.');
            if(!v[0].trim()&&section!=='band')throw new Error('Name slot '+(i+1)+' before saving.');
            v[0]=v[0].trim();v[1]=v[1].trim();
        }
    }
}
async function command(button){
    const [k,a,b]=button.dataset.do.split(':'),n=+a,i=chosen[page],list=config[page];
    if(k==='refreshModels'){discoverModels();return}
    if(k==='addExclude'){config.prefs.exclusions.push(['radial','']);changed();render();document.querySelector('[data-bind="prefs.exclusions.'+(config.prefs.exclusions.length-1)+'.1"]').focus();return}
    if(k==='delExclude'){config.prefs.exclusions.splice(n,1);changed();render();return}
    if(k==='excludeFile'){const path=await send('browse',{folder:false});if(path){config.prefs.exclusions[n][1]=path.split(/[\\/]/).pop();changed();render()}return}
    if(k.startsWith('element')){
        const els=config.prefs.elements;
        if(k==='elementAdd')els.push(a);
        else if(k==='elementRemove')els.splice(n,1);
        else reorder(els,n,n+(k==='elementUp'?-1:1));
        changed();render();return
    }
    if(k.startsWith('stat')){
        const v=config.prefs.stats;
        if(k==='statAdd')v.push(a);
        else if(k==='statRemove')v.splice(n,1);
        else reorder(v,n,n+(k==='statUp'?-1:1));
        changed();render();return
    }
    if(k==='block'){const v=config.prefs.blockedKeys,at=v.indexOf(a);if(at<0)v.push(a);else v.splice(at,1);v.sort((x,y)=>blockable.indexOf(x)-blockable.indexOf(y));changed();render();return}
    if(k==='mix'){const v=config.prefs.mixedSounds,at=v.indexOf(a);if(at<0)v.push(a);else v.splice(at,1);changed();render();return}
    if(k==='forgetWords'){
        if(!await confirmation('Forget all learned words?','The words and orders learned from your choices will be deleted. This cannot be undone.','Forget'))return;
        await send('forgetWords');status('Learned words deleted.');return
    }
    if(k==='blockAll'||k==='blockNone'){config.prefs.blockedKeys=k==='blockAll'?[...blockable]:[];changed();render();return}
    if(k==='play'){play();return}
    if(k==='go'){page=a;render(true);if(a==='spiral')play();return}
    if(k==='pick'){chosen[page]=n;render();return}
    if(k==='record'){recording=a;$('recordValue').textContent='Waiting for keys…';$('record').showModal();return}
    if(k==='add'){
        list.push([page==='keys'?'':page==='band'?'':'New action','spotify:']);chosen[page]=list.length-1;
    }else if(k==='remove'){
        if(!await confirmation('Remove this action?',caption(list[i])+' will be removed when you save.','Remove'))return;
        list.splice(i,1);draft={};
    }else if(k==='move'){reorder(list,i,i+n);chosen[page]=i+n;draft={}}
    else if(k==='revertSlot'){list[i]=[...original[page][i]];delete draft[page+i];delete fills[slot()[1]];}
    else if(k==='resetLook'){for(const key of ['scale','opacity','edge','top','closeDelay','motion','bars','codex'])config.prefs[key]=defaults[key];}
    else if(k==='resetSpiral'){for(const key of ['wheelMotion','wheelTurn','wheelReverse','wheelSpeed','wheelBounce','wheelGap'])config.prefs[key]=defaults[key];setTimeout(play);}
    else if(k==='delStep'||k==='addStep'){
        const items=slot()[1].split('|').map(s=>s.trim());if(k==='delStep')items.splice(n,1);else items.push('keys:Enter');setTarget(items.join(' | '));
    }else if(k==='browse'||k==='folderAction'||k==='folder'||k==='stepBrowse'){
        const path=await send('browse',{folder:k==='folderAction'||k==='folder'});if(!path)return;
        if(k==='folder')config.oc[a]=path;
        else if(k==='stepBrowse'){
            let steps=slot()[1].split('|').map(s=>s.trim());steps[n]='open:'+path;setTarget(steps.join(' | '))
        }else setTarget('open:'+path)
    }else if(k==='restore'){
        if(!await confirmation('Restore the Windows taskbar?','The floating bar and custom Start menu will turn off. Other settings stay unchanged.','Restore'))return;
        await send('restore');config.prefs.taskbar=original.prefs.taskbar=false;render();status('Windows taskbar restored.');return;
    }else if(k==='startOC'||k==='restartOC'||k==='refreshOC'){
        if(dirty&&JSON.stringify(config.oc)!==JSON.stringify(original.oc)&&!await confirmation('Reload OpenCapture?','Your unsaved changes to OpenCapture will be discarded.','Reload'))return;
        if(k!=='refreshOC'){
            status('Starting OpenCapture…');await send('startOC',{again:k==='restartOC'});
            while(!await send('startedOC'))await new Promise(r=>setTimeout(r,250));
        }
        config.oc=await send('reloadOC');original.oc=structuredClone(config.oc);render();status(config.oc?'OpenCapture connected.':'Start the updated OpenCapture application, then refresh.',!config.oc);return
    }else if(k==='addWord'){config.prefs.preferred.push(['',''])}
    else if(k==='deleteWord')config.prefs.preferred.splice(n,1);
    else if(k==='defaultPins'){config.prefs[pinFlag(a)]=false;config.prefs[a]=[]}
    else if(k.endsWith('Pin')||k==='addPath'){
        const values=pinList(a);
        if(k==='addPin'||k==='addPath'){
            const path=k==='addPath'?await send('browse',{folder:false}):document.querySelector('[data-bind="app"]').value;
            if(!path)return status('Choose an app first.',true);
            if(values.includes(path))return status('This app is already in the list.',true);
            values.push(path)
        }else if(k==='delPin')values.splice(+b,1);
        else reorder(values,+b,+b+(k==='upPin'?-1:1));
        config.prefs[a]=values;config.prefs[pinFlag(a)]=true
    }else return;
    changed();render();
    if(k==='addWord')document.querySelector('[data-bind="prefs.preferred.'+(config.prefs.preferred.length-1)+'.0"]').focus();
}
$('view').addEventListener('input',revise);
$('view').addEventListener('change',revise);
document.addEventListener('click',e=>{let b=e.target.closest('[data-do]');if(b)command(b).catch(problem)});
document.addEventListener('keydown',captureKeys,true);
document.addEventListener('keydown',e=>{const b=e.target.closest?.('g[data-do]');if(b&&(e.key==='Enter'||e.key===' ')){e.preventDefault();command(b).catch(problem)}});
$('cancelrecord').onclick=()=>$('record').close();
$('apply').onclick=async()=>{
    $('apply').disabled=true;$('undo').disabled=true;
    try{
        valid();$('view').inert=true;$('nav').inert=true;status('Saving…');
        const res=await send('save',{data:config,fills});adopt(res.data);render();
        status(res.running?'Saved and applied.':'Saved. Open LivePixel to use these settings.')
    }catch(e){changed(true);problem(e)}
    finally{$('view').inert=false;$('nav').inert=false}
};
$('undo').onclick=async()=>{
    if(await confirmation('Discard changes?','Restore the last saved settings on all pages.','Discard'))await load().catch(problem);
};
load().catch(problem);

