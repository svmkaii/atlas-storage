import { useEffect, useId, useRef, useState } from 'react';
import { AlertCircle, ArrowRight, Check, CircleHelp, LoaderCircle, X } from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import type { ReactNode } from 'react';

export function Button({children,icon: Icon,variant='primary',loading=false,...props}: React.ButtonHTMLAttributes<HTMLButtonElement> & {icon?:LucideIcon;variant?:'primary'|'secondary'|'ghost'|'danger';loading?:boolean}) {
  return <button {...props} className={`button button-${variant} ${props.className || ''}`} disabled={loading || props.disabled}>{loading ? <LoaderCircle size={16} className="spin" aria-hidden="true"/> : Icon ? <Icon size={16} aria-hidden="true"/> : null}{children}</button>;
}
export function HelpTip({text,label='Comprendre'}: {text:string;label?:string}) {
  const [open,setOpen] = useState(false); const id=useId();
  return <span className="help-wrap"><button type="button" className="help-button" aria-label={label} aria-expanded={open} aria-describedby={open?id:undefined} onClick={()=>setOpen(!open)} onBlur={()=>setOpen(false)} onKeyDown={e=>{if(e.key==='Escape')setOpen(false);}}><CircleHelp size={15}/></button>{open && <span id={id} role="tooltip" className="help-tooltip">{text}</span>}</span>;
}
export function EmptyState({icon:Icon,title,description,action,compact=false}: {icon:LucideIcon;title:string;description:string;action?:ReactNode;compact?:boolean}) {
  return <div className={`empty-state ${compact?'compact':''}`}><span className="empty-icon"><Icon size={25} strokeWidth={1.5}/></span><h3>{title}</h3><p>{description}</p>{action}</div>;
}
export function Notice({children,kind='info'}: {children:ReactNode;kind?:'info'|'warning'|'error'|'success'}) {
  const Icon=kind==='success'?Check:AlertCircle;
  return <div className={`notice notice-${kind}`} role={kind==='error'?'alert':'status'}><Icon size={17} aria-hidden="true"/><div>{children}</div></div>;
}
export function Modal({title,children,onClose,footer,wide=false}: {title:string;children:ReactNode;onClose:()=>void;footer?:ReactNode;wide?:boolean}) {
  const ref=useRef<HTMLDialogElement>(null); const titleId=useId();
  useEffect(()=>{const dialog=ref.current; const previous=document.activeElement as HTMLElement | null;dialog?.showModal();return()=>{dialog?.close();previous?.focus();};},[]);
  return <dialog ref={ref} className={`modal ${wide?'modal-wide':''}`} aria-labelledby={titleId} onCancel={e=>{e.preventDefault();onClose();}} onKeyDown={event=>{if(event.key!=='Tab')return;const dialog=ref.current;if(!dialog)return;const focusable=Array.from(dialog.querySelectorAll<HTMLElement>('button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], summary, [tabindex]:not([tabindex="-1"])')).filter(element=>element.getClientRects().length>0);const first=focusable[0];const last=focusable[focusable.length-1];if(!first){event.preventDefault();dialog.focus();return;}if(event.shiftKey&&(document.activeElement===first||!dialog.contains(document.activeElement))){event.preventDefault();last.focus();}else if(!event.shiftKey&&(document.activeElement===last||!dialog.contains(document.activeElement))){event.preventDefault();first.focus();}}} onClick={e=>{if(e.target===ref.current)onClose();}}><div className="modal-header"><h2 id={titleId}>{title}</h2><button className="icon-button" aria-label="Fermer" onClick={onClose}><X size={19}/></button></div><div className="modal-body">{children}</div>{footer && <div className="modal-footer">{footer}</div>}</dialog>;
}
export function SectionHeading({eyebrow,title,description,action}: {eyebrow?:string;title:string;description?:string;action?:ReactNode}) {
  return <div className="section-heading"><div>{eyebrow && <p className="eyebrow">{eyebrow}</p>}<h2>{title}</h2>{description && <p>{description}</p>}</div>{action}</div>;
}
export function TextLink({children,onClick}: {children:ReactNode;onClick:()=>void}) { return <button className="text-link" onClick={onClick}>{children}<ArrowRight size={14}/></button>; }
export function Loading({text='Chargement des informations…'}: {text?:string}) { return <div className="loading-line" role="status"><LoaderCircle size={18} className="spin"/>{text}</div>; }
