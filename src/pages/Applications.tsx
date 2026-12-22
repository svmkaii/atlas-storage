import { useEffect, useRef, useState } from 'react';
import { Blocks, ChevronRight, ExternalLink, FolderMinus, Gamepad2, RefreshCw, Search, ShieldCheck } from 'lucide-react';
import { useAtlas } from '../context';
import { api, errorMessage, isNative } from '../lib/api';
import { formatBytes } from '../lib/format';
import type { InstalledApp, Inventory, LeftoverCandidate, UninstallOutcome, UninstallPlan } from '../lib/types';
import { Button, EmptyState, Loading, Modal, Notice } from '../components/ui';
import { NativeNotice, PageHeading } from './Overview';
import './finish.css';

const sourceLabels:Record<string,string>={steam:'Steam',epic:'Epic Games',win32:'Windows',msi:'Windows Installer',msix:'Application Windows'};
const outcomeLabels:Record<string,string>={succeeded:'Procédure terminée',completed:'Procédure terminée',restart_needed:'Redémarrage nécessaire',cancelled:'Procédure annulée',failed:'La procédure a échoué',unknown:'Résultat à vérifier',launched:'Procédure lancée'};

export function Applications({games=false}:{games?:boolean}) {
  const {volume,preferences,setPreferences,notify,explore}=useAtlas();
  const [inventory,setInventory]=useState<Inventory|null>(null);
  const [evidence,setEvidence]=useState<InstalledApp[]>([]);
  const [loading,setLoading]=useState(false);
  const [error,setError]=useState('');
  const [refresh,setRefresh]=useState(0);
  const [search,setSearch]=useState('');
  const [source,setSource]=useState('');
  const [showUnassigned,setShowUnassigned]=useState(false);
  const [app,setApp]=useState<InstalledApp|null>(null);
  const [plan,setPlan]=useState<UninstallPlan|null>(null);
  const [outcome,setOutcome]=useState<UninstallOutcome|null>(null);
  const [busy,setBusy]=useState(false);
  const [phase,setPhase]=useState<'preparing'|'uninstalling'|'inspecting'|null>(null);
  const [leftovers,setLeftovers]=useState<LeftoverCandidate[]|null>(null);
  const [clock,setClock]=useState(Date.now());
  const request=useRef(0);

  useEffect(()=>{
    if(!isNative)return;let active=true;setLoading(true);setError('');
    Promise.all([api.inventory(),api.evidence()]).then(([value,prepared])=>{if(active){setInventory(value);setEvidence(Array.isArray(prepared)?prepared:[]);}})
      .catch(err=>{if(active)setError(errorMessage(err));}).finally(()=>{if(active)setLoading(false);});
    return()=>{active=false;};
  },[refresh]);
  useEffect(()=>{if(!plan)return;const timer=window.setInterval(()=>setClock(Date.now()),1000);return()=>window.clearInterval(timer);},[plan]);
  useEffect(()=>()=>{request.current++;},[]);

  const all=(games?inventory?.games:inventory?.applications)||[];
  const belongs=(item:InstalledApp)=>item.volumeIds.includes(volume?.id||'')||(showUnassigned&&item.volumeIds.length===0);
  const visible=all.filter(item=>belongs(item)&&(!search||`${item.name} ${item.publisher||''}`.toLocaleLowerCase('fr').includes(search.toLocaleLowerCase('fr')))&&(!source||item.source===source))
    .sort((a,b)=>(b.estimatedBytes||0)-(a.estimatedBytes||0)||a.name.localeCompare(b.name,'fr'));
  const prepared=evidence.filter(belongs);
  const unassigned=all.filter(item=>item.volumeIds.length===0).length;
  const expired=!!plan&&plan.expiresAt*1000<=clock;
  const select=(item:InstalledApp)=>{request.current++;setApp(item);setPlan(null);setOutcome(null);setLeftovers(null);};
  const prepare=async(item:InstalledApp)=>{
    const epoch=++request.current;setApp(item);setPlan(null);setOutcome(null);setLeftovers(null);setBusy(true);setPhase('preparing');
    try{const value=await api.uninstallPlan(item.id);if(epoch===request.current){setPlan(value);setClock(Date.now());}}
    catch(err){if(epoch===request.current)notify(errorMessage(err),true);}
    finally{if(epoch===request.current){setBusy(false);setPhase(null);}}
  };
  const inspectLeftovers=async(target=app)=>{
    if(!target)return;const epoch=request.current;setBusy(true);setPhase('inspecting');
    try{const value=await api.leftovers(target.id);if(epoch===request.current)setLeftovers(value);}
    catch(err){if(epoch===request.current)notify(errorMessage(err),true);}
    finally{if(epoch===request.current){setBusy(false);setPhase(null);}}
  };
  const uninstall=async()=>{
    if(!plan||expired)return;const epoch=request.current;setBusy(true);setPhase('uninstalling');
    try{const value=await api.uninstall(plan.id);if(epoch===request.current){setOutcome(value);setPlan(null);setRefresh(value=>value+1);}}
    catch(err){if(epoch===request.current)notify(errorMessage(err),true);}
    finally{if(epoch===request.current){setBusy(false);setPhase(null);}}
  };
  const close=()=>{if(!busy){request.current++;setApp(null);setPlan(null);setOutcome(null);setLeftovers(null);}};
  const exclude=(path:string)=>{
    if(!/^([a-zA-Z]:[\\/]|\\\\|\/)/.test(path)){notify('Cet emplacement ne fournit pas un chemin absolu exploitable.',true);return;}
    if(preferences.exclusions.includes(path)){notify('Cet emplacement est déjà exclu.');return;}
    setPreferences({...preferences,exclusions:[...preferences.exclusions,path]});
    notify('Cet emplacement sera exclu des prochaines analyses. Aucun fichier n’a été modifié.');
  };
  const successful=outcome?.status==='succeeded'||outcome?.status==='completed';

  return <>
    <PageHeading eyebrow="EXPLORER" title={games?'Votre bibliothèque, à sa juste place.':'Vos applications, simplement.'} description={games?'Des jeux identifiés par leurs manifestes, filtrés par volume.':'Les logiciels déclarés au système, avec leurs méthodes officielles de désinstallation.'}>
      <Button variant="secondary" icon={RefreshCw} disabled={!isNative||loading||busy} onClick={()=>setRefresh(value=>value+1)}>Actualiser</Button>
    </PageHeading>
    <NativeNotice/>{error&&<Notice kind="error">{error}</Notice>}{inventory?.warnings.map((warning,index)=><Notice key={index} kind="warning">{warning}</Notice>)}
    <div className="explorer-controls">
      <div className="local-search"><Search size={16}/><input aria-label={games?'Rechercher un jeu':'Rechercher une application'} placeholder={games?'Rechercher dans vos jeux…':'Rechercher une application…'} value={search} onChange={event=>setSearch(event.target.value)}/></div>
      <select aria-label="Plateforme d’installation" value={source} onChange={event=>setSource(event.target.value)}><option value="">Toutes les sources</option>{[...new Set(all.map(item=>item.source))].map(value=><option key={value} value={value}>{sourceLabels[value]||value}</option>)}</select>
    </div>
    {unassigned>0&&<label className="checkbox-label unassigned-control"><input type="checkbox" checked={showUnassigned} onChange={event=>setShowUnassigned(event.target.checked)}/> Inclure {unassigned} installation(s) dont le volume n’est pas établi <span>Ces installations seront clairement identifiées.</span></label>}
    {loading?<Loading text="Lecture des installations déclarées et des manifestes…"/>:visible.length===0?<EmptyState icon={games?Gamepad2:Blocks} title={isNative?(games?'Aucun jeu identifié sur ce volume':'Aucune application attribuée à ce volume'):'L’inventaire est disponible dans l’application desktop'} description={isNative?'Certaines installations ne déclarent pas leur emplacement. Les fichiers exécutables seuls ne suffisent pas à identifier une application ou un jeu.':'ATLAS lit les informations d’installation présentes sur votre ordinateur. Aucun logiciel n’est inventé dans cet aperçu.'}/>:<section className="panel application-list">
      <div className="application-list-heading"><span>{visible.length} {games?'jeu(s)':'application(s)'}</span><span>Plus volumineux d’abord · tailles déclarées</span></div>
      {visible.map(item=><article className="application-row" key={item.id}>
        <span className="app-monogram" aria-hidden="true">{item.name.slice(0,2).toUpperCase()}</span>
        <button className="application-name" onClick={()=>select(item)}><strong>{item.name}</strong><span>{item.publisher||sourceLabels[item.source]||item.source}{item.version?` · ${item.version}`:''}{item.volumeIds.length===0?' · Volume non établi':''}</span></button>
        <span className="source-chip">{sourceLabels[item.source]||item.source}</span>
        <div className="application-size"><strong>{item.estimatedBytes===null||item.estimatedBytes===undefined?'Non mesurée':formatBytes(item.estimatedBytes,preferences.units)}</strong><span>{item.sizeSource||'Taille non vérifiée'}</span></div>
        <Button variant="secondary" disabled={!item.uninstallAvailable} title={item.uninstallAvailable?'Lance la procédure officielle du logiciel après une confirmation.':item.uninstallReason||'Aucune procédure officielle utilisable n’a été identifiée.'} onClick={()=>void prepare(item)}>Désinstaller</Button>
        <button className="icon-button" aria-label={`Voir les détails de ${item.name}`} onClick={()=>select(item)}><ChevronRight size={17}/></button>
      </article>)}
    </section>}
    {prepared.length>0&&<section className="panel application-list"><div className="application-list-heading"><span>Préparations enregistrées</span><span>Ces références ne prouvent pas une désinstallation terminée.</span></div>{prepared.map(item=><article className="application-row" key={item.id}><span className="app-monogram" aria-hidden="true">{item.name.slice(0,2).toUpperCase()}</span><div className="application-name"><strong>{item.name}</strong><span>Emplacement d’installation enregistré avant la procédure officielle</span></div><Button variant="secondary" onClick={()=>{select({...item,uninstallAvailable:false,uninstallReason:'Cette préparation ne prouve pas que le logiciel est encore installé. Actualisez l’inventaire pour le vérifier.'});void inspectLeftovers(item);}}>Examiner les fichiers restants</Button></article>)}</section>}
    <div className="explainer-inline"><ShieldCheck size={21}/><div><strong>Le bon chemin pour désinstaller.</strong><p>ATLAS utilise la procédure prévue par le logiciel ou son launcher. Il ne remplace jamais une désinstallation par la suppression de son dossier. Les sauvegardes ne sont pas supprimées automatiquement.</p></div></div>

    {app&&<Modal wide title={outcome?outcomeLabels[outcome.status]||'Résultat de l’opération':plan?'Avant de désinstaller':app.name} onClose={close} footer={<>
      <Button variant="secondary" disabled={busy} onClick={close}>{outcome?'Terminer':'Annuler'}</Button>
      {!outcome&&(plan?<Button variant="danger" loading={busy} disabled={expired} onClick={()=>void uninstall()}>Lancer la désinstallation officielle</Button>:<Button variant="secondary" disabled={!app.uninstallAvailable} loading={busy} onClick={()=>void prepare(app)}>Préparer la désinstallation</Button>)}
    </>}>
      <ol className="operation-steps" aria-label="Étapes de la désinstallation"><li aria-current={!plan&&!outcome?'step':undefined}>1 · Choisir</li><li aria-current={plan&&!busy?'step':undefined}>2 · Vérifier</li><li aria-current={phase==='uninstalling'?'step':undefined}>3 · Désinstaller</li><li aria-current={outcome?'step':undefined}>4 · Examiner</li></ol>
      {phase==='uninstalling'&&<div className="official-process"><Loading text="La procédure officielle est en cours…"/><p>Suivez les instructions de la fenêtre du logiciel. Pour annuler, utilisez son propre bouton d’annulation. ATLAS attend son résultat et n’arrête pas brutalement le programme.</p></div>}
      {outcome?<>
        <Notice kind={outcome.status==='failed'?'error':successful?'success':outcome.status==='cancelled'||outcome.status==='unknown'?'warning':'info'}>{outcome.message}</Notice>
        {(outcome.status==='unknown'||outcome.status==='launched')&&<p className="modal-intro">Le résultat complet n’a pas pu être établi. Suivez les instructions du logiciel ou du launcher, puis actualisez l’inventaire. Aucun espace libéré n’est estimé.</p>}
        {outcome.status==='cancelled'&&<p className="modal-intro">La procédure indique une annulation. Des modifications peuvent déjà avoir été effectuées par le logiciel ; ATLAS ne les annule pas à sa place.</p>}
        {outcome.restartRequired&&<Notice kind="warning">La procédure indique qu’un redémarrage est nécessaire. ATLAS ne redémarre pas votre ordinateur automatiquement.</Notice>}
        {outcome.inventoryPresence!==null&&outcome.inventoryPresence!==undefined&&<p className="muted">{outcome.inventoryPresence?'L’installation est encore déclarée dans l’inventaire.':'L’installation n’est plus déclarée dans l’inventaire consulté.'} Cette vérification ne prouve pas l’absence de tous ses fichiers.</p>}
        {preferences.advanced&&<dl className="detail-grid"><div><dt>Code de sortie</dt><dd>{outcome.exitCode??'Non disponible'}</dd></div><div><dt>Processus suivi</dt><dd>{outcome.processId??'Non disponible'}</dd></div></dl>}
        <Button variant="secondary" icon={RefreshCw} onClick={()=>{setRefresh(value=>value+1);close();}}>Actualiser l’inventaire</Button>
      </>:plan?<>
        <p className="modal-intro">ATLAS va utiliser la procédure officielle de <strong>{plan.name}</strong>.</p>
        <dl className="detail-grid"><div><dt>Méthode</dt><dd>{plan.method}</dd></div><div><dt>Procédure</dt><dd>{plan.commandDescription}</dd></div></dl>
        {plan.warnings.map((warning,index)=><Notice key={index} kind="warning">{warning}</Notice>)}
        {expired&&<Notice kind="warning">Cette préparation a expiré. Relancez-la pour vérifier à nouveau les informations du logiciel.<Button variant="secondary" disabled={busy} onClick={()=>void prepare(app)}>Préparer à nouveau</Button></Notice>}
        <Notice kind="warning">Cette action peut retirer le logiciel de votre ordinateur. Son propre programme peut demander d’autres confirmations ou une autorisation Windows. Vos sauvegardes ne seront pas ciblées par ATLAS.</Notice>
      </>:<>
        <p className="modal-intro">{app.publisher||'Éditeur non renseigné'} · {sourceLabels[app.source]||app.source}</p>
        <dl className="detail-grid"><div><dt>Version</dt><dd>{app.version||'Non disponible'}</dd></div><div><dt>Taille déclarée</dt><dd>{app.estimatedBytes!==null&&app.estimatedBytes!==undefined?formatBytes(app.estimatedBytes,preferences.units):'Non disponible'}</dd></div><div><dt>Origine de la taille</dt><dd>{app.sizeSource||'Aucune mesure fiable'}</dd></div><div><dt>Dernière utilisation</dt><dd>Non établie</dd></div></dl>
        {app.installLocation&&<><label className="field-label">Emplacement déclaré</label><p className="path-box">{app.installLocation}</p><div className="finish-actions">{app.volumeIds.includes(volume?.id||'')&&<Button variant="secondary" icon={ExternalLink} onClick={()=>{close();explore(app.installLocation||undefined);}}>Voir ses fichiers dans l’analyse</Button>}<Button variant="ghost" icon={FolderMinus} onClick={()=>exclude(app.installLocation!)}>Exclure des prochaines analyses</Button></div></>}
        {!app.uninstallAvailable&&<Notice kind="warning">{app.uninstallReason||'Aucune procédure de désinstallation exploitable n’a été identifiée.'}</Notice>}
        <Notice>Les tailles déclarées par les installateurs sont des estimations, sauf indication explicite d’une mesure. Les réglages partagés et les sauvegardes ne sont jamais considérés comme des résidus certains sur une simple correspondance de nom.</Notice>
      </>}
      {!plan&&<div className="leftover-review"><hr/><h3>Les emplacements associés</h3><p className="muted">{outcome?'Après avoir terminé la procédure officielle, examinez les emplacements déclarés qui existent encore.':'Examinez la présence des emplacements déclarés par le logiciel.'} Un dossier présent n’est pas automatiquement un résidu et peut contenir vos préférences ou sauvegardes.</p><Button variant="secondary" icon={Search} disabled={!inventory?.supported} loading={busy} onClick={()=>void inspectLeftovers()}>{outcome?'Examiner les fichiers restants':'Examiner les emplacements associés'}</Button>{leftovers!==null&&(leftovers.length===0?<Notice>Aucun emplacement associé encore présent n’a été trouvé dans les métadonnées disponibles. Cela ne prouve pas l’absence de tous les résidus.</Notice>:leftovers.map(candidate=><article key={candidate.path} className="leftover-candidate"><span className="risk-label">À vérifier · aucune suppression proposée</span><p className="path-box">{candidate.path}</p><ul>{candidate.evidence.map((value,index)=><li key={index}>{value}</li>)}</ul><Notice kind="warning">{candidate.risk}</Notice><Button variant="ghost" icon={FolderMinus} onClick={()=>exclude(candidate.path)}>Exclure des prochaines analyses</Button></article>))}</div>}
    </Modal>}
  </>;
}
