// No framework, file access or persistence required. The host owns its settings.
const ids = ['chroma-bloom','ember','jade','monochrome','nebula','parchment']
const modes = ['light','dark','system']
const roles = 'canvas panel raised text muted border controlBorder primary onPrimary hover pressed selection onSelection focus success warning error secondary sliderFill'.split(' ')
const groups = ['controls','fields','navigation','feedback','collections']
const color = /^#[a-f0-9]{6}([a-f0-9]{2})?$/i
function requireField(valid, path) {
  if (!valid) throw new Error('Ungültiger Chroma-Export · '+path)
}
function size(value, path) {
  requireField(Number.isFinite(value) && value >= 0 && value <= 10000, path)
  return value
}
export function validate(p) {
  requireField(p?.version===1 && p.designTokens?.version==='1.0.0','version / designTokens.version')
  const keys=p.allowedThemes
  requireField(Array.isArray(keys) && keys.includes(p.theme) && keys.every(k=>ids.includes(k))
    && new Set(keys).size===keys.length && Object.keys(p.themeTokens??{}).length===keys.length,'allowedThemes')
  requireField(p.showThemePicker===(keys.length>1),'showThemePicker')
  requireField(modes.includes(p.mode),'mode')
  requireField(['clear','studio','petal'].includes(p.style),'style')
  requireField(['standard','fan'].includes(p.variant) &&
    (p.variant!=='fan'||(p.theme==='chroma-bloom'&&p.style==='petal')),'variant')
  for (const key of keys) {
    const t=p.themeTokens[key]
    requireField(t && typeof t.name==='string' && t.name.trim(),key+'.name')
    requireField(t.variant===(key==='chroma-bloom'?p.variant:'standard'),key+'.variant')
    for(const mode of ['light','dark']) for(const role of roles){
      const v=t.roles?.[mode]?.[role]
      requireField(typeof v==='string' && color.test(v),key+'.roles.'+mode+'.'+role)
    }
    for(const f of ['heading','ui']){
      const font=t.typography?.[f]
      requireField(typeof font==='string' && /^[\w -]{1,80}$/.test(font),key+'.typography.'+f)
    }
    for(const r of ['control','panel']) size(t.radius?.[r],key+'.radius.'+r)
    for(const g of groups)requireField(t.components?.[g] && typeof t.components[g]==='object' && !Array.isArray(t.components[g]),key+'.components.'+g)
    const gradient=t.components.gradient
    requireField(t.variant==='fan'?Array.isArray(gradient?.stops)&&gradient.stops.length===6&&gradient.stops.every(v=>typeof v==='string'&&color.test(v)):gradient===undefined,key+'.gradient')
  }
  for(const k of ['gap','pad','margin','control','row'])size(p.spacing?.[k],'spacing.'+k)
  for(const k of ['feedbackMs','panelMs','dialogMs'])size(p.motion?.[k],'motion.'+k)
  for(const k of ['touch','pointer','tv'])size(p.designTokens.input?.[k]?.target,'input.'+k)
  if(p.appColors!==undefined){
    const object=v=>v!==null&&typeof v==='object'&&!Array.isArray(v)
    const rgb=v=>typeof v==='string'&&/^#[a-f0-9]{6}$/i.test(v)
    requireField(object(p.appColors),'appColors')
    for(const [key,item] of Object.entries(p.appColors)){
      const path='appColors.'+key
      requireField(/^[a-zA-Z][a-zA-Z0-9_]{0,47}$/.test(key)&&!['constructor','prototype'].includes(key),path)
      requireField(object(item)&&typeof item.label==='string'&&item.label.trim()&&rgb(item.base)
        &&['text','border','background','icon'].includes(item.usage)&&['auto','manual'].includes(item.adjustment)
        &&object(item.values)&&Object.keys(item.values).length===keys.length,path)
      for(const id of keys)for(const scheme of ['light','dark']){
        const pair=item.values[id]?.[scheme]
        requireField(rgb(pair?.normal)&&rgb(pair?.selected),path+'.'+id+'.'+scheme)
      }
    }
  }
  return p
}

export function resolve(p,choice={},env={}) {
  validate(p)
  const theme=p.allowedThemes.includes(choice?.theme)?choice.theme:p.theme
  const mode=modes.includes(choice?.mode)?choice.mode:p.mode
  const scheme=mode==='system'?(env.dark?'dark':'light'):mode
  const t=p.themeTokens[theme],v={}
  for(const r of roles)v[r]=t.roles[scheme][r]
  v.info=color.test(t.roles[scheme].info)?t.roles[scheme].info:v.primary
  for(const k of ['gap','pad','margin','control','row'])v[k]=p.spacing[k]+'px'
  v.target=Math.max(p.spacing.control,p.designTokens.input[env.tv?'tv':env.touch?'touch':'pointer'].target)+'px'
  v.radius=t.radius.control+'px'
  v.panelRadius=t.radius.panel+'px'
  v.heading='"'+t.typography.heading+'", '+(t.typography.heading==='Fraunces'?'serif':'sans-serif')
  v.ui='"'+t.typography.ui+'", sans-serif'
  for(const k of ['feedback','panel','dialog'])v[k+'Time']=(env.reduced?0:p.motion[k+'Ms'])+'ms'
  v.track=t.variant==='fan'?'linear-gradient(90deg,'+t.components.gradient.stops.join(',')+')':v.sliderFill
  const appColors=Object.create(null)
  for(const [key,item] of Object.entries(p.appColors||{})){
    const pair=item.values[theme][scheme]
    appColors[key]={normal:pair.normal,selected:pair.selected}
    v['app-'+key+'-normal']=pair.normal
    v['app-'+key+'-selected']=pair.selected
  }
  return {appColors,theme,mode,scheme,style:p.style,variant:t.variant,components:t.components,vars:v}
}

// One scope per app root. Call dispose before removing it or replacing the project.
export function mount(root,project,{choice={},onChange=()=>{},tv=false,media=q=>window.matchMedia(q)}={}) {
  const p=validate(project)
  const dark=media('(prefers-color-scheme: dark)'),reduce=media('(prefers-reduced-motion: reduce)'),touch=media('(pointer: coarse)')
  let state,disposed=false
  const before=new Map(),attrs=new Map()
  function paint(next){
    if(disposed)throw new Error('Chroma scope disposed')
    state=resolve(p,next,{dark:dark.matches,reduced:reduce.matches,touch:touch.matches,tv})
    for(const [key,value] of Object.entries(state.vars)){
      const name='--ch-'+key.replace(/[A-Z]/g,l=>'-'+l.toLowerCase())
      if(!before.has(name))before.set(name,[root.style.getPropertyValue(name),root.style.getPropertyPriority(name)])
      root.style.setProperty(name,value)
    }
    for(const k of ['theme','mode','scheme','style','variant']){
      const attr='data-ch-'+k
      if(!attrs.has(attr))attrs.set(attr,root.getAttribute(attr))
      root.setAttribute(attr,state[k])
    }
    onChange(state)
    return state
  }
  const sync=()=>paint(state)
  paint(choice)
  for(const m of [dark,reduce,touch])m.addEventListener('change',sync)
  return {
    get current(){return state},
    choices:p.allowedThemes.map(id=>({id,name:p.themeTokens[id].name})).sort((a,b)=>a.name.localeCompare(b.name,'de-CH')),
    showThemePicker:p.showThemePicker,
    select(patch){return paint({theme:state.theme,mode:state.mode,...patch})},
    dispose(){
      if(disposed)return
      disposed=true
      for(const m of [dark,reduce,touch])m.removeEventListener('change',sync)
      for(const [k,[v,priority]] of before)v?root.style.setProperty(k,v,priority):root.style.removeProperty(k)
      for(const [k,v] of attrs)v===null?root.removeAttribute(k):root.setAttribute(k,v)
    }
  }
}
