import {useEffect,useLayoutEffect,useId,useRef,useState} from 'react'
import {groups,nodes} from './architecture'
import './floating.css'

const skins=['Мембраны','Орбиты','Капли']
const cluster=[['tls','sync','processor'],['asrtls','whisper'],['llmtls','api','ollama']]
const layouts=[
 [[365,195],[492,172],[593,237]],
 [[300,192],[530,166],[623,236]],
 [[264,194],[491,140],[687,245]]
]
const offsets=[[-25,-35],[26,1],[-19,38]]
const centers=(count,skin)=>layouts[count-1].map(([x,y],i)=>[x,y+(skin===1?[12,30,-32][i]:skin===2?[-16,22,17][i]:0)])
const icons={desktop:'M-8 -7h16v10H-8z M0 3v4 M-5 7H5',mobile:'M-5 -9h10v18H-5z M-1 6h2',server:'M-8 -8h16v6H-8z M-8 1h16v6H-8z'}
export function Diagram(){
 const [count,setCount]=useState(1),[skin,setSkin]=useState(0)
 const svg=useRef(null),pointer=useRef(null),target=useRef(null)
 const uid=useId().replace(/:/g,'')
 useLayoutEffect(()=>{target.current=centers(count,skin)},[count,skin])
 useEffect(()=>{
  const root=svg.current, blobs=[...root.querySelectorAll('.membrane')], labels=[...root.querySelectorAll('.cluster-label')],rings=[...root.querySelectorAll('.shell-line')]
  const links=[...root.querySelectorAll('[data-edge]')], points=[...root.querySelectorAll('[data-node]')],packets=[...root.querySelectorAll('.packet')]
  const media=matchMedia('(prefers-reduced-motion: reduce)')
  let current=target.current.map(v=>[...v]),frame,last,visible=false
  function tick(t){
   const calm=media.matches,k=calm?1:1-Math.exp(-Math.min(t-(last??t),50)/175)
   last=t
   const positions={desktop:[64,136],mobile:[64,271]}
   current=current.map(([x,y],i)=>{
    const goal=target.current[i]
    x+=(goal[0]-x)*k;y+=(goal[1]-y)*k
    const bob=calm?0:Math.sin(t/1900+i)*2
    for(const el of [blobs[i],rings[i]])el.setAttribute('transform',`translate(${x} ${y+bob})`)
    labels[i].setAttribute('transform',`translate(${x-(i===1?18:0)} ${y+bob+79})`)
    cluster[i].forEach((id,j)=>{positions[id]=[x+offsets[j][0],y+bob+offsets[j][1]]})
    return [x,y]
   })
   points.forEach((g,i)=>{
    const id=g.dataset.node,p=positions[id],mouse=pointer.current
    if(!calm){const dx=mouse?mouse.x-p[0]:0,dy=mouse?mouse.y-p[1]:0,f=Math.max(0,1-Math.hypot(dx,dy)/100)*.3;p[0]+=dx*f+Math.sin(t/1800+i)*2;p[1]+=dy*f}
    g.setAttribute('transform',`translate(${p})`)
   })
   links.forEach((el,i)=>{const [a,b]=el.dataset.edge.split(' ').map(id=>positions[id]);el.setAttribute('d',`M${a} L${b}`);const progress=calm?.5:(t/2600+i*.23)%1;packets[i].setAttribute('cx',a[0]+(b[0]-a[0])*progress);packets[i].setAttribute('cy',a[1]+(b[1]-a[1])*progress)})
   if(visible&&!calm)frame=requestAnimationFrame(tick)
  }
  const refresh=()=>{cancelAnimationFrame(frame);tick(performance.now())}
  const obs=new IntersectionObserver(([entry])=>{visible=entry.isIntersecting;refresh()});obs.observe(root)
  const changes=new MutationObserver(refresh);changes.observe(root,{attributes:true,attributeFilter:['data-mode']})
  refresh();media.addEventListener('change',refresh)
  return ()=>{obs.disconnect();changes.disconnect();cancelAnimationFrame(frame);media.removeEventListener('change',refresh)}
 },[])
 return <section className={'bubble-lab skin-'+skin}><h2>Как связаны сервисы</h2><div className="bubble-controls"><nav aria-label="Оформление">{skins.map((s,i)=><button key={s} aria-pressed={i===skin} onClick={()=>setSkin(i)}>{s}</button>)}</nav><nav aria-label="Размещение">{['Один сервер','Несколько серверов'].map((s,i)=><button key={s} aria-pressed={Boolean(i)===(count>1)} onClick={()=>setCount(i?3:1)}>{s}</button>)}{count>1&&<select aria-label="Количество серверов" value={count} onChange={e=>setCount(+e.target.value)}><option value="2">2 сервера</option><option value="3">3 сервера</option></select>}</nav></div>
 <div className="bubble-scroll"><svg ref={svg} data-mode={count+'-'+skin} viewBox="0 0 820 415" aria-label="Устройства и серверные сервисы" onPointerLeave={()=>pointer.current=null} onPointerMove={e=>{if(e.pointerType==='mouse')pointer.current=new DOMPoint(e.clientX,e.clientY).matrixTransform(svg.current.getScreenCTM().inverse())}}>
 <defs><filter id={'goo'+uid} x="-35%" y="-50%" width="170%" height="200%"><feGaussianBlur stdDeviation="11"/><feColorMatrix type="matrix" values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  0 0 0 19 -8"/></filter><radialGradient id={'fluid'+uid} cx="35%" cy="24%" r="80%"><stop stopColor="var(--gleam)"/><stop offset=".74" stopColor="var(--deep)"/><stop offset="1" stopColor="var(--rim)"/></radialGradient></defs>
 <g filter={'url(#goo'+uid+')'}>{cluster.map(([id])=><ellipse key={id} className="membrane" rx="96" ry="101" fill={'url(#fluid'+uid+')'}/>)}</g>
 {cluster.map(([id])=><g key={id} className="shell-line"><ellipse rx="87" ry="94"/><ellipse rx="75" ry="87"/></g>)}
 {groups[0][2].map(([a,b])=><path key={a+b} data-edge={a+' '+b} className="bubble-wire"/>)}
 {groups[0][2].map(([a,b])=><circle key={a+b} className="packet" r={skin===2?3.8:2.2}/>)}
 {['Задачи','Речь','Текст'].map(s=><g className="cluster-label" key={s}><path d={icons.server} transform="translate(-25 -4) scale(.7)"/><text x="5">{s}</text></g>)}
 {nodes.map(([id,name])=><a key={id} href={'#/docs/'+id}><g data-node={id}><rect x="-49" y="-13" width="98" height="26" rx="13"/>{icons[id]&&<path d={icons[id]} transform="translate(-35 0) scale(.8)"/>}<text x={icons[id]?8:0} y="4">{name}</text></g></a>)}</svg></div></section>
}
