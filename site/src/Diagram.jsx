import {useCallback,useEffect,useLayoutEffect,useId,useRef,useState} from 'react'
import {groups,nodes,serviceTech} from './architecture'
import {docsHref,serviceSections} from './docs-routes'
import './floating.css'

const easeOut = progress => 1 - (1 - progress) ** 2
const cluster=[['tls','sync','processor'],['asrtls','whisper'],['llmtls','api','ollama']]
const layouts=[
 [[309,190],[492,258],[650,155]],
 [[258,193],[550,252],[694,146]],
 [[231,180],[491,270],[710,102]]
]
const offsets=[[-24,-59],[22,0],[-21,59]]
const taskOffsets=[[-55,-12],[4,53],[51,-54]]
const icons={desktop:'M-8 -7h16v10H-8z M0 3v4 M-5 7H5',mobile:'M-5 -9h10v18H-5z M-1 6h2',server:'M-8 -8h16v6H-8z M-8 1h16v6H-8z'}
const journeys = {
 desktop: ['desktop','tls','sync','tls','desktop'],
 mobile: ['mobile','tls','sync','tls','mobile',null,'sync','asrtls','whisper','asrtls','sync','processor','llmtls','api','ollama','api','llmtls','processor','sync',null,'mobile','tls','sync','tls','mobile']
}
const names = Object.fromEntries(nodes.map(([id,name])=>[id,name]))
const trailSlots = [0,1]
const viewTops = [0, -19, -46]
export function Diagram({stableFrame=false}){
 const [count,setCount]=useState(1)
 const [selected,setSelected]=useState(null)
 const detail=useRef(null),trigger=useRef(null),stage=useRef(null)
 const selectedNode=nodes.find(([id])=>id===selected)
 function inspect(id,element){
  if(selected===id){
   dismiss()
   return
  }
  trigger.current=element
  setSelected(id)
 }
 function dismiss(){
  setSelected(null)
  trigger.current?.focus({preventScroll:true})
 }
 useLayoutEffect(()=>{
  if(!selected||!detail.current||!trigger.current)return
  const panel=detail.current, bounds=stage.current.getBoundingClientRect()
  const anchor=trigger.current.getBoundingClientRect()
  const below=anchor.bottom-bounds.top+8
  const left=Math.max(0,Math.min(anchor.left-bounds.left,bounds.width-panel.offsetWidth))
  const top=below+panel.offsetHeight<=bounds.height?below:Math.max(0,anchor.top-bounds.top-panel.offsetHeight-8)
  panel.style.left=left+'px'
  panel.style.top=top+'px'
  panel.focus({preventScroll:true})
 },[selected])
 useEffect(()=>{
  if(!selected)return
  function closeOutside(event){
   if(detail.current?.contains(event.target)||trigger.current?.contains(event.target))return
   setSelected(null)
  }
  document.addEventListener('pointerdown',closeOutside,true)
  return ()=>document.removeEventListener('pointerdown',closeOutside,true)
 },[selected])
 const svg=useRef(null),pointer=useRef(null),target=useRef(null)
 const trip=useRef(null)
 const [status,setStatus]=useState('')
 const send=useCallback(client=>{
   trip.current={route:journeys[client],step:0,time:0}
   const root=svg.current
   setStatus('Отправка · '+names[client])
   root.dispatchEvent(new Event('start-request'))
 },[])
 useEffect(()=>{
  if(!stableFrame)return
  const launch=()=>send('mobile')
  window.addEventListener('pts:gallery-android-journey',launch)
  return ()=>window.removeEventListener('pts:gallery-android-journey',launch)
 },[stableFrame,send])
 const uid=useId().replace(/:/g,'')
 useLayoutEffect(()=>{target.current=layouts[count-1]},[count])
 useEffect(()=>{
  const root=svg.current, blobs=[...root.querySelectorAll('.membrane')], labels=[...root.querySelectorAll('.cluster-label')],rings=[...root.querySelectorAll('.shell-line')]
  const links=[...root.querySelectorAll('[data-edge]')], points=[...root.querySelectorAll('[data-node]')],packets=[...root.querySelectorAll('.packet')]
  const media=matchMedia('(prefers-reduced-motion: reduce)')
  let current=target.current.map(v=>[...v]),frame,last,visible=false
  const shellSpeed=current.map(()=>[0,0])
  const motion=Object.fromEntries(nodes.map(([id])=>[id,{x:0,y:0,vx:0,vy:0}]))
  const tracer=root.querySelector('.request-tracer')
  const trails=trailSlots.map(index=>({
   path:root.querySelector(`[data-trail="${index}"]`),
   gradient:root.querySelector(`[data-trail-gradient="${index}"]`),
   fade:null,
  }))
  let activeTrail=0
  function retireTrail(){
   const trail=trails[activeTrail]
   if(!trail.path.hasAttribute('d'))return
   trail.fade=trail.path.animate([{opacity:1},{opacity:0}],{duration:240,easing:'ease-out',fill:'forwards'})
   activeTrail=1-activeTrail
   const next=trails[activeTrail]
   next.fade?.cancel()
   next.fade=null
   next.path.removeAttribute('d')
  }
  function clearTrails(){
   for(const trail of trails){
    trail.fade?.cancel()
    trail.fade=null
    trail.path.removeAttribute('d')
   }
  }
  function tick(t){
   const calm=media.matches,dt=Math.max(0,Math.min(t-(last??t),32))/1000
   if(calm&&trails.some(trail=>trail.path.hasAttribute('d')))clearTrails()
   last=t
   const positions={desktop:[64,136],mobile:[64,271]}
   current=current.map(([x,y],i)=>{
    const anchor=target.current[i], mouse=pointer.current
    const dx=mouse?mouse.x-anchor[0]:0, dy=mouse?mouse.y-anchor[1]:0
    const influence=calm?0:Math.max(0,1-Math.hypot(dx,dy)/145)
    const goal=[anchor[0]+dx*influence*.29,anchor[1]+dy*influence*.29]
    blobs[i].setAttribute('rx',123+Math.abs(dx)*influence*.12)
    blobs[i].setAttribute('ry',122+Math.abs(dy)*influence*.12)
    const velocity=shellSpeed[i]
    for(const axis of [0,1])velocity[axis]=(velocity[axis]+(goal[axis]-current[i][axis])*85*dt)*Math.exp(-12*dt)
    x=calm?goal[0]:x+velocity[0]*dt;y=calm?goal[1]:y+velocity[1]*dt
    const bob=calm?0:Math.sin(t/1600+i)*3.2
    for(const el of [blobs[i],rings[i]])el.setAttribute('transform',`translate(${x} ${y+bob})`)
    labels[i].setAttribute('transform',`translate(${x-(i===1?18:0)} ${y+bob+88})`)
    const anchors=i===0?taskOffsets:offsets
    cluster[i].forEach((id,j)=>{positions[id]=[x+anchors[j][0],y+bob+anchors[j][1]]})
    return [x,y]
   })
   const entries=Object.entries(positions)
   const forces=entries.map(([id,anchor],i)=>{
    const m=motion[id], mouse=pointer.current
    const dx=mouse?mouse.x-anchor[0]:0,dy=mouse?mouse.y-anchor[1]:0
    const pull=Math.max(0,1-Math.hypot(dx,dy)/110)*.26
    return [(dx*pull+Math.sin(t/1550+i)*2-m.x)*84,(dy*pull-m.y)*84]
   })
   for(let i=0;i<entries.length;i++)for(let j=i+1;j<entries.length;j++){
    const [id,a]=entries[i],[other,b]=entries[j]
    const dx=(b[0]+motion[other].x-a[0]-motion[id].x)/134
    const dy=(b[1]+motion[other].y-a[1]-motion[id].y)/70
    const distance=Math.max(.001,Math.hypot(dx,dy))
    const pressure=1300*Math.max(0,1-distance)/distance
    forces[i][0]-=pressure*dx;forces[j][0]+=pressure*dx
    forces[i][1]-=pressure*dy;forces[j][1]+=pressure*dy
   }
   entries.forEach(([id,p],i)=>{
    const m=motion[id]
    if(calm){m.x=m.y=m.vx=m.vy=0;return}
    const damping=Math.exp(-14*dt)
    m.vx=(m.vx+forces[i][0]*dt)*damping
    m.vy=(m.vy+forces[i][1]*dt)*damping
    m.x+=m.vx*dt;m.y+=m.vy*dt
    p[0]+=m.x;p[1]+=m.y
   })
   points.forEach(g=>{
    g.setAttribute('transform',`translate(${positions[g.dataset.node]})`)
   })
   links.forEach((el,i)=>{
    const [from,to]=el.dataset.edge.split(' '), a=positions[from], b=positions[to]
    el.setAttribute('d',`M${a} L${b}`)
    const phase=calm?.5:easeOut((t/2600+i*.23)%1)
    packets[i].setAttribute('cx',a[0]+(b[0]-a[0])*phase)
    packets[i].setAttribute('cy',a[1]+(b[1]-a[1])*phase)
   })
   const run=trip.current
   if(run){
    const from=run.route[run.step],to=run.route[run.step+1]
    const a=positions[from],b=positions[to]
    const dx=b[0]-a[0],dy=b[1]-a[1],length=Math.hypot(dx,dy)||1
    run.time+=dt
    const progress=Math.min(1,run.time/.47)
    const phase=easeOut(progress)
    const x=a[0]+dx*phase,y=a[1]+dy*phase
    tracer.setAttribute('visibility',calm?'hidden':'visible')
    tracer.setAttribute('transform',`translate(${x} ${y})`)
    if(!calm&&phase>0){
     const tail=Math.max(0,phase-100/length)
     const tailX=a[0]+dx*tail,tailY=a[1]+dy*tail
     const {path,gradient}=trails[activeTrail]
     gradient.setAttribute('x1',tailX)
     gradient.setAttribute('y1',tailY)
     gradient.setAttribute('x2',x)
     gradient.setAttribute('y2',y)
     path.setAttribute('d',`M${tailX} ${tailY} L${x} ${y}`)
    }
    if(progress===1){
     if(!calm){
      motion[to].vx+=dx*150/length
      motion[to].vy+=dy*150/length
      retireTrail()
     }
     run.step++;run.time=0
     if(run.step===run.route.length-1){
      setStatus('Ответ получен · '+names[to]);trip.current=null;tracer.setAttribute('visibility','hidden')
     }else if(run.route[run.step+1]===null){
      run.step+=2;tracer.setAttribute('visibility','hidden')
      setStatus(to==='mobile'?'Запись принята · фоновая обработка':'Обработка завершена · Android проверяет результат')
     }else setStatus('Запрос · '+names[to])
    }
   }
   if(visible&&!document.hidden&&(!calm||trip.current))frame=requestAnimationFrame(tick)
  }
  function refresh(){
   cancelAnimationFrame(frame)
   last=undefined
   if(!document.hidden)tick(performance.now())
  }
  function startRequest(){
   if(!media.matches)retireTrail()
   refresh()
  }
  function changeMotion(event){
   if(event.matches)clearTrails()
   refresh()
  }
  const obs=new IntersectionObserver(([entry])=>{visible=entry.isIntersecting;refresh()});obs.observe(root)
  const changes=new MutationObserver(refresh);changes.observe(root,{attributes:true,attributeFilter:['data-mode']})
  root.addEventListener('start-request',startRequest);refresh();media.addEventListener('change',changeMotion)
  document.addEventListener('visibilitychange',refresh)
  return ()=>{
   root.removeEventListener('start-request',startRequest)
   obs.disconnect()
   changes.disconnect()
   cancelAnimationFrame(frame)
   trails.forEach(trail=>trail.fade?.cancel())
   media.removeEventListener('change',changeMotion)
   document.removeEventListener('visibilitychange',refresh)
  }
 },[])
 return <section className="bubble-lab" onKeyDown={event=>{
  if(event.key==='Escape'&&selected){event.stopPropagation();dismiss()}
 }}>
  <h2>Как это работает</h2>
  <div className="bubble-controls">
   <div>
    <p>Оболочка показывает сервер, а узлы внутри — сервисы в Docker-контейнерах.</p>
    <nav aria-label="Размещение">{['Один сервер','Два сервера','Три сервера'].map((label,index)=>
     <button key={label} type="button" aria-pressed={count===index+1} onClick={()=>setCount(index+1)}>{label}</button>
    )}</nav>
   </div>
   <div className="demo-controls">
    <p>Запустите пример, чтобы проследить запрос и&nbsp;ответ.</p>
    <nav aria-label="Демонстрация запросов">
     <button type="button" onClick={()=>send('desktop')}>Запрос с Desktop</button>
     <button type="button" onClick={()=>send('mobile')}>Запись с Android</button>
    </nav>
    <p className="request-status" role="status">{status}</p>
   </div>
  </div>
  <p className="edition-scroll-help">Прокрутите схему по горизонтали, чтобы увидеть все&nbsp;сервисы.</p>
  <div className="bubble-stage" ref={stage}>
 <div className="bubble-scroll" tabIndex={0} role="region" aria-label="Схема сервисов с горизонтальной прокруткой"><svg ref={svg} data-mode={count} viewBox={`0 ${stableFrame ? -46 : viewTops[count - 1]} 850 455`} aria-label="Устройства и серверные сервисы" onPointerLeave={()=>pointer.current=null} onPointerMove={e=>{if(e.pointerType==='mouse')pointer.current=new DOMPoint(e.clientX,e.clientY).matrixTransform(svg.current.getScreenCTM().inverse())}}>
 <defs><radialGradient id={'halo'+uid}><stop stopColor="#fffbb8"/><stop offset=".25" stopColor="#ffed79" stopOpacity=".9"/><stop offset=".58" stopColor="#ffd65a" stopOpacity=".36"/><stop offset="1" stopColor="#ffcf40" stopOpacity="0"/></radialGradient><filter id={'goo'+uid} x="-35%" y="-50%" width="170%" height="200%"><feGaussianBlur stdDeviation="11"/><feColorMatrix type="matrix" values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  0 0 0 19 -8"/></filter><radialGradient id={'fluid'+uid} cx="35%" cy="24%" r="80%"><stop stopColor="var(--gleam)"/><stop offset=".74" stopColor="var(--deep)"/><stop offset="1" stopColor="var(--rim)"/></radialGradient>
 {trailSlots.map(index=><linearGradient key={index} id={`tail-${uid}-${index}`} data-trail-gradient={index} gradientUnits="userSpaceOnUse">
  <stop stopColor="#ffdf78" stopOpacity="0"/>
  <stop offset=".55" stopColor="#ffe99d" stopOpacity=".28"/>
  <stop offset="1" stopColor="#fff6ca"/>
 </linearGradient>)}
 </defs>
 <g filter={'url(#goo'+uid+')'}>{cluster.map(([id])=><ellipse key={id} className="membrane" rx="123" ry="122" fill={'url(#fluid'+uid+')'}/>)}</g>
 {cluster.map(([id])=><g key={id} className="shell-line"><ellipse rx="87" ry="94"/><ellipse rx="75" ry="87"/></g>)}
 {groups[0][2].map(([a,b])=><path key={a+b} data-edge={a+' '+b} className="bubble-wire"/>)}
 {groups[0][2].map(([a,b])=><circle key={a+b} className="packet" r="2.2"/>)}
 {['Задачи','Речь','Текст'].map(s=><g className="cluster-label" key={s}><path d={icons.server} transform="translate(-25 -4) scale(.7)"/><text x="5">{s}</text></g>)}
 {trailSlots.map(index=><path key={index} className="request-tail" data-trail={index} stroke={`url(#tail-${uid}-${index})`} aria-hidden="true"/>)}
 <g className="request-tracer" visibility="hidden"><circle r="9" fill={'url(#halo'+uid+')'}/><circle r="2.4" fill="#ffffdf"/></g>
 {nodes.map(([id,name])=><a key={id} role="button" href={docsHref(serviceSections[id])} aria-label={name} aria-expanded={selected===id} aria-controls={selected===id?'service-'+uid:undefined} onClick={event=>{event.preventDefault();inspect(id,event.currentTarget)}} onKeyDown={event=>{if(event.key===' '){event.preventDefault();inspect(id,event.currentTarget)}}}><g data-node={id}><rect x="-49" y="-16" width="98" height="32" rx="13"/>{icons[id]&&<path d={icons[id]} transform="translate(-35 0) scale(.8)"/>}<text x={icons[id]?8:0} y={serviceTech[id]?-1:4}>{name}</text>{serviceTech[id]&&<text className="service-tech" y="11">{serviceTech[id]}</text>}</g></a>)}</svg></div>
  {selectedNode&&<aside ref={detail} id={'service-'+uid} className="service-detail" tabIndex={-1} aria-labelledby={'service-name-'+uid}>
   <div className="service-detail-heading">
    <h3 id={'service-name-'+uid}>{selectedNode[1]}</h3>
    <button type="button" className="service-detail-close" aria-label="Закрыть подсказку" onClick={dismiss}>
     <svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M4 4l8 8m0-8-8 8"/></svg>
    </button>
   </div>
   <p>{selectedNode[2]}</p>
   <a href={docsHref(serviceSections[selected])}>Страница в документации</a>
  </aside>}
  </div>
 </section>
}
