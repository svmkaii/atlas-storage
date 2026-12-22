import { useState } from 'react';
import { Activity, RefreshCw } from 'lucide-react';
import { api, errorMessage, isNative } from '../lib/api';
import { formatCount, formatDate } from '../lib/format';
import type { HardwareReport } from '../lib/types';
import { Button, HelpTip, Loading, Notice, SectionHeading } from './ui';

const healthLabel=(value:string)=>({healthy:'Correct selon Windows',warning:'Avertissement de Windows',unhealthy:'Problème signalé par Windows',unknown:'Non disponible'} as Record<string,string>)[value.toLowerCase()]||value||'Non disponible';
const mediaLabel=(value:string)=>({ssd:'SSD',hdd:'Disque dur',scm:'Mémoire persistante'} as Record<string,string>)[value.toLowerCase()]||'Type non établi';
const count=(value:number|null)=>value===null?'Non disponible':formatCount(value);
export function HardwarePanel(){
  const [report,setReport]=useState<HardwareReport|null>(null);
  const [loading,setLoading]=useState(false);const [error,setError]=useState('');
  const refresh=async()=>{setLoading(true);setError('');try{setReport(await api.hardware());}catch(e){setError(errorMessage(e));}finally{setLoading(false);}};
  return <section className="panel hardware-panel"><SectionHeading title="État des disques physiques" description="Consultez les indications matérielles que Windows et le pilote acceptent de fournir." action={<Button variant="secondary" icon={RefreshCw} disabled={!isNative||loading} onClick={()=>void refresh()} title="Lit les informations matérielles locales. Aucun réglage du disque n’est modifié.">{report?'Actualiser':'Consulter'}</Button>}/>
    <p className="muted">L’espace libre décrit le remplissage, pas la santé du disque. <HelpTip text="Ces indications viennent de Windows. Certains SSD et pilotes ne fournissent pas tous les compteurs. Une valeur absente reste inconnue ; ATLAS n’invente pas un pourcentage de santé."/></p>
    {error&&<Notice kind="error">{error}</Notice>}
    {loading?<Loading text="Lecture des informations disponibles auprès de Windows…"/>:report&&<>
      {report.warnings.map((warning,i)=><Notice key={i} kind="warning">{warning}</Notice>)}
      {report.devices.length===0?<p className="muted">Aucune information matérielle exploitable n’a été fournie.</p>:report.devices.map(device=><article className="hardware-device" key={device.storageDeviceId}>
        <div><Activity size={18}/><h3>{device.name||'Disque physique'}</h3><span className="muted">{mediaLabel(device.mediaType)}{device.physicalDiskIds.length?` · ${device.physicalDiskIds.join(', ')}`:' · association aux volumes non établie'}</span></div>
        <dl><div><dt>Statut fourni par Windows</dt><dd>{healthLabel(device.healthStatus)}</dd></div><div><dt>Température</dt><dd>{device.temperatureCelsius===null?'Non disponible':`${device.temperatureCelsius} °C`}</dd></div><div><dt>Endurance annoncée consommée <HelpTip text="Estimation d’usure fournie par le pilote. Ce nombre n’est pas un pourcentage de santé restante et peut ne pas être disponible."/></dt><dd>{device.wearPercentUsed===null?'Non disponible':`${device.wearPercentUsed} %`}</dd></div><div><dt>Heures de fonctionnement</dt><dd>{count(device.powerOnHours)}</dd></div><div><dt>Erreurs de lecture non corrigées</dt><dd>{count(device.readErrorsUncorrected)}</dd></div><div><dt>Erreurs d’écriture non corrigées</dt><dd>{count(device.writeErrorsUncorrected)}</dd></div></dl>
        {device.counterWarning&&<Notice>{device.counterWarning}</Notice>}
      </article>)}
      <p className="muted">Lecture du {formatDate(report.sampledUnix)} · Source : fournisseur de stockage Windows.</p>
    </>}
  </section>;
}
