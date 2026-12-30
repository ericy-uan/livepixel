// Only this page asks for history. Keep the composer and in-flight reply intact
// when another settings tab is open or a preference changes in the overlay.
const conversations=(()=>{
    const state={list:[],id:'',turns:[],run:'',busy:false,draft:'',filter:'',notice:'',sequence:0,loaded:false};
    const active=()=>page==='conversations'&&!!$('conversationLog');
    const call=(action,arg={})=>send('conversations',{action,...arg});
    const inProgress=()=>state.busy||!!state.run;
    const duration=n=>!Number.isFinite(n)?'—':n<1000?n+' ms':(n/1000).toFixed(2)+' s';
    const seconds=n=>Number.isFinite(n)?n.toFixed(1)+' tokens/s':'— tokens/s';
    function notifyChat(text){
        state.notice=text;
        if(active())$('conversationNotice').textContent=text;
    }
    function failed(error){notifyChat(error.message||String(error))}
    function stamp(time){
        const d=new Date(time);
        return d.toDateString()===new Date().toDateString()
            ?d.toLocaleTimeString([],{hour:'2-digit',minute:'2-digit',hour12:false})
            :d.toLocaleDateString([],{day:'numeric',month:'short',year:d.getFullYear()===new Date().getFullYear()?undefined:'numeric'});
    }
    function list(){
        if(!active())return;
        const rows=state.list.filter(t=>t.title.toLowerCase().includes(state.filter.trim().toLowerCase()));
        $('conversationList').innerHTML=rows.map(t=>
            '<button class="threadRow'+(t.id===state.id?' current':'')+'" data-thread="'+escapeText(t.id)+'" '+
            (t.id===state.id?'aria-current="true" ':'')+(inProgress()?'disabled ':'')+'title="'+escapeText(t.title)+'">'+
            '<span>'+escapeText(t.title)+'</span><small>'+t.count+(t.count===1?' reply':' replies')+'<time>'+escapeText(stamp(t.updated))+'</time></small></button>'
        ).join('')||'<p class="noChats">'+(state.filter?'No matching conversations':'Your Start conversations will appear here.')+'</p>';
    }
    async function refresh(){
        const rows=await call('list');
        if(!active())return;
        state.list=rows;
        list();
        if(!state.loaded){
            state.loaded=true;
            if(!state.id&&!state.draft&&!inProgress()&&rows.length)await open(rows[0].id);
        }else if(state.id&&!inProgress()){
            const current=rows.find(t=>t.id===state.id);
            if(current&&current.count>state.turns.length)await open(state.id);
        }
    }
    function timing(measure,pending){
        const parts=[];
        const loading=pending&&!Number.isFinite(measure?.firstMs);
        const count=measure?.tokens;
        if(Number.isFinite(count))parts.push(count+(count===1?' token':' tokens'));
        else if(pending)parts.push(loading?'0 tokens':'— tokens');
        const speed=measure?.tokensPerSecond;
        parts.push(seconds(speed??(loading||pending&&Number.isFinite(count)?0:null)));
        if(!pending||Number.isFinite(measure?.firstMs))parts.push('First token '+duration(measure?.firstMs));
        return parts.join('   ·   ');
    }
    function controls(){
        if(!active())return;
        const busy=inProgress();
        const input=$('conversationInput');
        $('chatNew').disabled=busy;
        $('chatDelete').disabled=busy||!state.id||!state.list.some(t=>t.id===state.id);
        $('chatSend').innerHTML=ic(state.run?'stop':'up');
        $('chatSend').title=state.run?'Stop generating':'Send message';
        $('chatSend').setAttribute('aria-label',$('chatSend').title);
        $('chatSend').disabled=state.busy||(!state.run&&(!state.draft.trim()||!original.prefs.askAi));
        input.placeholder=state.turns.length?'Ask a follow-up':'Ask a question';
        input.setAttribute('aria-label',input.placeholder);
        $('chatTitle').textContent=state.turns[0]?.question||'New chat';
        $('chatTitle').title=$('chatTitle').textContent;
        list();
    }
    function turnNode(t,i){
        const entry=document.createElement('article');
        entry.className='chatExchange';
        entry.innerHTML='<div class="chatUser"></div><div class="chatReply"><div class="answerText"></div><progress class="chatLoad" max="100" aria-label="Loading model" hidden></progress><div class="chatSources"></div>'+
            '<div class="chatStats"><span></span><button class="copyChat" aria-label="Copy answer" title="Copy answer" data-copy="'+i+'">'+ic('copy')+'</button></div></div>';
        entry.querySelector('.chatUser').textContent=t.question;
        updateTurn(entry,t);
        return entry;
    }
    // Steps that Start carried out are saved with a sign in front. Show an icon instead.
    const stepIcons={'✓':'check','✕':'close','●':'arrow','○':'ecca'};
    function says(box,text){
        if(!/^[✓✕●○]  /m.test(text)){box.textContent=text;return}
        box.replaceChildren(...text.split('\n').map(line=>{
            const row=document.createElement('div'), icon=line.slice(1,3)==='  '&&stepIcons[line[0]];
            if(!icon){row.textContent=line||'\u00a0';return row}
            row.className='stepRow';
            row.innerHTML=ic(icon)+'<span></span>';
            row.querySelector('span').textContent=line.slice(3);
            return row;
        }));
    }
    function updateTurn(entry,t){
        const progress=entry.querySelector('.chatLoad');
        progress.hidden=!(t.pending&&Number.isFinite(t.loading)&&t.loading<100);
        if(!progress.hidden)progress.value=t.loading;
        says(entry.querySelector('.answerText'),progress.hidden?
            (t.answer||t.failed||(t.pending?timing(t.timing,true):'Stopped.')):
            'Loading model   ·   '+(t.loading?'≈':'')+t.loading+'%');
        entry.querySelector('.chatStats span').textContent=t.answer?(t.model?t.model+'   ·   ':'')+timing(t.timing,t.pending):'';
        entry.querySelector('.copyChat').hidden=!t.answer;
        const sources=entry.querySelector('.chatSources');
        if(sources.references!==t.references){
            const refs=sources.references=t.references;
            sources.replaceChildren();
            if(refs?.note)sources.textContent=refs.note;
            const links=(refs?.sources||[]).slice(0,3);
            for(const [index,source] of links.entries()){
                const b=document.createElement('button');
                b.className='sourceLink';
                b.title=source.label+' · '+source.title;
                b.setAttribute('aria-label',b.title);
                b.dataset.source=source.url;
                b.innerHTML=ic('e774')+'<span></span>';
                const duplicate=links.some((other,i)=>i!==index&&other.label===source.label);
                b.querySelector('span').textContent=source.label==='Wikipedia'?source.title:source.label+(duplicate?' · '+(index+1):'');
                sources.append(b);
            }
        }
    }
    function timeline(){
        if(!active())return;
        const log=$('conversationLog');
        log.replaceChildren(...state.turns.map(turnNode));
        if(!state.turns.length){
            log.innerHTML='<div class="chatBlank">'+ic('inbox')+'<h2>Start a conversation</h2><p>Ask here or choose a saved conversation.</p></div>';
        }
        log.scrollTop=log.scrollHeight;
        controls();
    }
    async function open(id){
        if(inProgress())return;
        const sequence=++state.sequence;
        const chat=id?await call('read',{thread:id}):{id:'',turns:[]};
        if(sequence!==state.sequence||inProgress())return;
        if(state.id!==id)state.draft='';
        state.id=chat.id;
        state.turns=chat.turns;
        notifyChat('');
        if(active()){
            $('conversationInput').value=state.draft;
            timeline();
            resize();
        }
    }
    function resize(){
        if(!active())return;
        const e=$('conversationInput');
        e.style.height='auto';
        e.style.height=Math.min(120,Math.max(28,e.scrollHeight))+'px';
    }
    async function submit(){
        if(state.busy)return;
        if(state.run){
            await call('stop');
            if(state.run)finish('Stopped.');
            return;
        }
        const question=state.draft.trim();
        if(!question)return;
        state.busy=true;
        state.sequence++;
        notifyChat('');
        controls();
        try{
            const job=await call('send',{thread:state.id,question});
            state.run=job.run;
            state.id=job.thread;
            state.turns.push({question,answer:'',timing:{},pending:true});
            state.draft='';
            if(active()){
                $('conversationInput').value='';
                resize();
                timeline();
                $('conversationInput').focus();
            }
        }finally{
            state.busy=false;
            controls();
        }
    }
    function finish(error){
        const turn=state.turns.at(-1);
        state.run='';
        turn.pending=false;
        if(error){
            if(turn.answer)notifyChat(error);else turn.failed=error;
            if(!state.list.some(t=>t.id===state.id)&&!state.turns.some(t=>t.timing?.tokensPerSecond))state.id='';
        }
        if(active()){
            const log=$('conversationLog');
            if(log.lastElementChild)updateTurn(log.lastElementChild,turn);
            controls();
            refresh().catch(failed);
        }
    }
    function message(m){
        if(m.run!==state.run||!m.run||m.thread!==state.id)return;
        const turn=state.turns.at(-1);
        if(m.text)turn.answer+=m.text;
        if(m.model)turn.model=m.model;
        if(m.references)turn.references=m.references;
        if(Number.isFinite(m.loading))turn.loading=m.loading;
        if(m.timing)turn.timing=m.timing;
        if(active()){
            const log=$('conversationLog');
            const following=log.scrollHeight-log.scrollTop-log.clientHeight<56;
            updateTurn(log.lastElementChild,turn);
            if(following)log.scrollTop=log.scrollHeight;
        }
        if(m.done)finish(m.error);
    }
    async function click(e){
        const b=e.target.closest('button');
        if(!b)return;
        if(b.dataset.thread)return open(b.dataset.thread);
        if(b.dataset.source)return call('source',{url:b.dataset.source});
        if(b.dataset.copy!==undefined){
            const text=state.turns[Number(b.dataset.copy)]?.answer;
            if(!text)return;
            const box=document.createElement('textarea');
            box.value=text;
            box.style.cssText='position:fixed;left:-5000px';
            document.body.append(box);
            box.select();
            const ok=document.execCommand('copy');
            box.remove();
            if(!ok)throw new Error('Could not copy this answer.');
            b.innerHTML=ic('check');
            setTimeout(()=>{if(b.isConnected)b.innerHTML=ic('copy')},1200);
        }
        if(b.id==='chatSend')return submit();
        if(b.id==='chatNew'){
            await open('');
            state.draft='';
            $('conversationInput').value='';
            $('conversationInput').focus();
            controls();
        }
    }
    async function removeThread(thread){
        if(thread!==state.id||inProgress()||!active())return;
        state.busy=true;
        state.sequence++;
        controls();
        try{
            await call('delete',{thread});
        }finally{
            state.busy=false;
            controls();
        }
        state.list=state.list.filter(t=>t.id!==thread);
        await open('');
        await refresh();
    }

    // A click or assistive Invoke alone can never remove a conversation. Tie
    // the hold to the original thread and cancel when the target disappears.
    function bindDelete(button){
        const duration=800;
        let hold=null;
        function cancel(){
            if(!hold)return;
            const current=hold;
            hold=null;
            cancelAnimationFrame(current.frame);
            current.listeners.abort();
            if(current.pointer!==undefined&&button.hasPointerCapture(current.pointer))
                button.releasePointerCapture(current.pointer);
            button.classList.remove('holding');
            button.style.removeProperty('--remaining');
        }
        function tick(){
            if(!hold)return;
            if(!active()||!button.isConnected||button.disabled||state.id!==hold.thread||
               inProgress()||document.hidden||!document.hasFocus())return cancel();
            const elapsed=performance.now()-hold.start;
            button.style.setProperty('--remaining',Math.max(0,1-elapsed/duration));
            if(elapsed<duration){
                hold.frame=requestAnimationFrame(tick);
                return;
            }
            const thread=hold.thread;
            cancel();
            removeThread(thread).catch(failed);
        }
        function begin(pointer,key){
            if(hold||button.disabled||!state.id||!active()||inProgress())return;
            button.focus({preventScroll:true});
            if(pointer!==undefined)button.setPointerCapture(pointer);
            const listeners=new AbortController();
            const opts={signal:listeners.signal};
            hold={pointer,key,listeners,thread:state.id,start:performance.now()};
            window.addEventListener('blur',cancel,opts);
            document.addEventListener('visibilitychange',cancel,opts);
            window.addEventListener('keydown',e=>{
                if(e.key==='Escape'){e.preventDefault();cancel()}
                else if(e.key!==hold?.key)cancel();
            },{capture:true,signal:listeners.signal});
            button.classList.add('holding');
            hold.frame=requestAnimationFrame(tick);
        }
        button.onpointerdown=e=>{
            if(e.button!==0||!e.isPrimary||e.ctrlKey||e.altKey||e.metaKey)return;
            e.preventDefault();
            begin(e.pointerId);
        };
        button.onpointermove=e=>{
            if(e.pointerId!==hold?.pointer)return;
            const r=button.getBoundingClientRect();
            if(!(e.buttons&1)||e.clientX<r.left||e.clientX>=r.right||e.clientY<r.top||e.clientY>=r.bottom)cancel();
        };
        button.onpointerup=button.onpointercancel=button.onlostpointercapture=button.onpointerleave=e=>{
            if(e.pointerId===hold?.pointer)cancel();
        };
        button.onkeydown=e=>{
            if(![' ','Enter'].includes(e.key)||e.ctrlKey||e.altKey||e.metaKey)return;
            e.preventDefault();
            if(!e.repeat)begin(undefined,e.key);
        };
        button.onkeyup=e=>{
            if(e.key===hold?.key){e.preventDefault();cancel()}
        };
        button.onblur=cancel;
        button.oncontextmenu=e=>{e.preventDefault();cancel()};
    }
    function render(){
        $('view').innerHTML='<div id="chatPage"><div class="chatHeader"><h1>Conversations</h1>'+
            '<span class="onDevice">'+ic('shield')+escapeText(original.prefs.aiModel||'Local model')+' · On this PC</span>'+
            '<button id="chatNew">'+ic('e710')+'New chat</button></div>'+
            '<div class="chatColumns"><div class="chatHistory"><label>'+ic('search')+
            '<input id="conversationFilter" aria-label="Search conversations" placeholder="Search conversations" autocomplete="off" spellcheck="false"></label>'+
            '<div id="conversationList"></div></div><div class="chatWindow">'+
            '<div class="chatTitleRow"><h2 id="chatTitle"></h2><button type="button" aria-label="Hold to delete conversation" title="Hold for 0.8 seconds to delete" id="chatDelete">'+ic('trash')+'<svg class="holdProgress" viewBox="0 0 36 36" aria-hidden="true"><circle cx="18" cy="18" r="16.5" pathLength="1"/></svg></button></div>'+
            '<div id="conversationLog" role="log" aria-label="Messages" aria-live="off"></div>'+
            '<div id="conversationNotice" role="status"></div><div class="chatComposer">'+
            '<textarea rows="1" maxlength="6000" autocomplete="off" spellcheck="false" id="conversationInput"></textarea>'+
            '<button id="chatSend" aria-label="Send message"></button></div></div></div></div>';
        const input=$('conversationInput');
        bindDelete($('chatDelete'));
        input.value=state.draft;
        $('conversationFilter').value=state.filter;
        $('conversationFilter').oninput=e=>{state.filter=e.target.value;list()};
        input.oninput=()=>{state.draft=input.value;resize();controls()};
        input.onkeydown=e=>{
            if(e.key==='Enter'&&!e.shiftKey&&!e.isComposing&&e.keyCode!==229){
                e.preventDefault();
                if(!inProgress()&&!$('chatSend').disabled)submit().catch(failed);
            }
        };
        $('chatPage').onclick=e=>click(e).catch(failed);
        timeline();
        resize();
        notifyChat(original.prefs.askAi?state.notice:'Enable local answers in Start menu settings to send messages.');
        refresh().catch(failed);
    }
    return {render,message,activate(){if(active())refresh().catch(failed)}};
})();
