import type { Category, Preferences } from './types';
export const categories: Record<Category, {label: string; color: string; explanation: string}> = {
  games: {label:'Jeux', color:'#899bff', explanation:'Jeux identifiés grâce à leurs manifestes d’installation.'},
  applications: {label:'Applications', color:'#6aaee8', explanation:'Fichiers d’applications associés à des emplacements connus.'},
  videos: {label:'Vidéos', color:'#ba9be6', explanation:'Vidéos identifiées par leur format de fichier.'},
  images: {label:'Images', color:'#e1a67d', explanation:'Photos et images identifiées par leur format.'},
  audio: {label:'Audio', color:'#d68ca9', explanation:'Musique et enregistrements audio.'},
  documents: {label:'Documents', color:'#82c9ad', explanation:'Documents, feuilles de calcul, PDF et textes.'},
  development: {label:'Développement', color:'#c4bb7b', explanation:'Fichiers liés aux projets et outils de développement. Leur présence ne signifie pas qu’ils sont inutiles.'},
  archives: {label:'Archives', color:'#a4adc1', explanation:'Archives compressées et images disque.'},
  system: {label:'Système', color:'#7c8ba6', explanation:'Emplacements système reconnus. Ces fichiers sont protégés.'},
  other: {label:'Autres', color:'#79808f', explanation:'Fichiers dont la catégorie n’est pas établie.'},
};
export function formatBytes(bytes: number, units: Preferences['units'] = 'decimal'): string {
  const base = units === 'binary' ? 1024 : 1000;
  const labels = units === 'binary' ? ['o','Kio','Mio','Gio','Tio','Pio'] : ['o','Ko','Mo','Go','To','Po'];
  if (!Number.isFinite(bytes) || bytes < 0) return 'Non disponible';
  const exponent = bytes === 0 ? 0 : Math.min(Math.floor(Math.log(bytes) / Math.log(base)), labels.length - 1);
  return `${new Intl.NumberFormat('fr-FR', {maximumFractionDigits: exponent < 2 ? 0 : 1}).format(bytes / base ** exponent)} ${labels[exponent]}`;
}
export function formatCount(count: number): string { return new Intl.NumberFormat('fr-FR').format(count); }
export function formatDate(unix: number | null): string { return unix === null ? 'En cours' : new Intl.DateTimeFormat('fr-FR', {dateStyle:'medium', timeStyle:'short'}).format(new Date(unix * 1000)); }
export function getPreferences(): Preferences {
  const defaults: Preferences = {theme:'dark',reducedMotion:false,advanced:false,units:'decimal',exclusions:[],onboardingDismissed:false,textScale:100};
  try {
    const saved = JSON.parse(localStorage.getItem('atlas.preferences') || '{}') as Partial<Preferences>;
    return {...defaults, theme: ['dark','light','system'].includes(saved.theme || '') ? saved.theme! : defaults.theme, reducedMotion:saved.reducedMotion === true, advanced:saved.advanced === true, units:saved.units === 'binary' ? 'binary' : 'decimal', exclusions:Array.isArray(saved.exclusions) ? saved.exclusions.filter((path): path is string => typeof path === 'string') : [], onboardingDismissed:saved.onboardingDismissed === true,textScale:[100,110,125,150].includes(Number(saved.textScale))?Number(saved.textScale):100};
  } catch { return defaults; }
}
