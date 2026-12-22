import { expect, test, type Page } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';
import { files, installNativeFixture, nativeCalls, snapshots, volumes } from './native-fixture';

// Transport fixtures are confined to this test file. Production has no simulated data.
async function installFinishTransport(page:Page) {
  await installNativeFixture(page);
  await page.goto('/');
  await expect(page.getByText('uniquement-C.txt',{exact:true})).toBeVisible();
  await page.evaluate(({fixtureFiles,fixtureSnapshots,fixtureVolumes})=>{
    const host=window as unknown as {
      __TAURI_INTERNALS__:{invoke:(command:string,args?:Record<string,unknown>)=>Promise<unknown>};
      __ATLAS_TEST_CALLS__:{command:string;args:Record<string,unknown>}[];
      __ATLAS_TEST_RELEASE_UNINSTALL__?:()=>void;
    };
    const previous=host.__TAURI_INTERNALS__.invoke;
    const app={id:'isolated-test-app',name:'Application isolée de test',publisher:'Fixture QA',version:'1.0',installLocation:fixtureVolumes[0].mountPoint,estimatedBytes:null,sizeSource:null,source:'msi',volumeIds:[fixtureVolumes[0].id],uninstallAvailable:true,uninstallReason:null};
    host.__TAURI_INTERNALS__.invoke=async(command,args={})=>{
      if(['cleaning_catalog','prepare_uninstall','launch_uninstall','inspect_leftovers','list_applications'].includes(command))host.__ATLAS_TEST_CALLS__.push({command,args});
      if(command==='list_applications')return {applications:[app],games:[],warnings:[],supported:true};
      if(command==='cleaning_catalog'){
        const index=fixtureSnapshots.findIndex(scan=>scan.id===args.scanId);
        const file=fixtureFiles[index];const scan=fixtureSnapshots[index];
        const candidate={path:file.path,name:file.name,logical_bytes:file.logical_bytes,modified_unix:file.modified_unix,age_seconds:3600,kind:'temporary',reason:'Emplacement temporaire isolé de test, aucun fichier réel ciblé.',risk:'review_required',confidence:'verified_location'};
        return {scan_id:scan.id,volume_id:scan.volume_id,root:scan.root,categories:[{kind:'temporary',label:'Fichiers temporaires de test',description:'Fixture isolée pour vérifier la sélection manuelle.',logical_bytes:file.logical_bytes,file_count:1}],entries:[candidate],total:1,offset:0,limit:50,inspected_entries:1,truncated:false,warnings:[]};
      }
      if(command==='prepare_uninstall')return {id:'isolated-uninstall-plan',appId:app.id,name:app.name,method:'Windows Installer',commandDescription:'Procédure isolée de test',warnings:[],expiresAt:Math.floor(Date.now()/1000)+300};
      if(command==='launch_uninstall')return new Promise(resolve=>{host.__ATLAS_TEST_RELEASE_UNINSTALL__=()=>resolve({status:'cancelled',message:'Le désinstalleur de test a signalé une annulation.',restartRequired:false,exitCode:1602,inventoryPresence:true,processId:42});});
      if(command==='inspect_leftovers')return [];
      return previous(command,args);
    };
  },{fixtureFiles:files,fixtureSnapshots:snapshots,fixtureVolumes:volumes});
}

test('les pistes de nettoyage restent manuelles et suivent le volume',async({page})=>{
  await installFinishTransport(page);
  await page.getByRole('button',{name:'Nettoyage',exact:true}).click();
  const selectC=page.getByRole('checkbox',{name:`Examiner ${files[0].path}`,exact:true});
  await expect(selectC).not.toBeChecked();
  await page.screenshot({path:'/tmp/atlas-cleanup-test.png',fullPage:true});
  await selectC.check();
  await page.getByRole('button',{name:'Vérifier ma sélection',exact:true}).click();
  const review=page.getByRole('dialog',{name:'Vérifier votre sélection'});
  await expect(review).toBeVisible();
  await expect(review.getByRole('button',{name:'Confirmer la mise en quarantaine'})).toBeDisabled();
  await review.getByRole('button',{name:'Annuler',exact:true}).click();
  expect((await nativeCalls(page)).filter(call=>call.command==='quarantine')).toHaveLength(0);
  await page.getByRole('combobox',{name:'Volume sélectionné'}).selectOption(volumes[1].id);
  await expect(page.getByRole('checkbox',{name:`Examiner ${files[1].path}`,exact:true})).not.toBeChecked();
  await expect(page.getByRole('checkbox',{name:`Examiner ${files[0].path}`,exact:true})).toHaveCount(0);
  await expect(page.getByRole('button',{name:'Vérifier ma sélection',exact:true})).toHaveCount(0);
  const calls=(await nativeCalls(page)).filter(call=>call.command==='cleaning_catalog');
  expect(calls.at(-1)?.args.scanId).toBe(snapshots[1].id);
});

test('la désinstallation attend le résultat officiel et expose une annulation',async({page})=>{
  await installFinishTransport(page);
  await page.getByRole('button',{name:'Applications',exact:true}).click();
  await page.getByRole('button',{name:'Désinstaller',exact:true}).click();
  const preparation=page.getByRole('dialog',{name:'Avant de désinstaller'});
  await expect(preparation).toBeVisible();
  await page.screenshot({path:'/tmp/atlas-uninstall-test.png'});
  await preparation.getByRole('button',{name:'Lancer la désinstallation officielle',exact:true}).click();
  await expect(preparation.getByText('La procédure officielle est en cours…',{exact:true})).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(preparation).toBeVisible();
  await expect(preparation.getByRole('button',{name:'Annuler',exact:true})).toBeDisabled();
  expect((await nativeCalls(page)).filter(call=>call.command==='launch_uninstall')).toHaveLength(1);
  await page.evaluate(()=>(window as unknown as {__ATLAS_TEST_RELEASE_UNINSTALL__:()=>void}).__ATLAS_TEST_RELEASE_UNINSTALL__());
  const result=page.getByRole('dialog',{name:'Procédure annulée'});
  await expect(result).toBeVisible();
  await expect(result).toContainText('Des modifications peuvent déjà avoir été effectuées');
  await expect(result).toContainText('L’installation est encore déclarée');
  await expect(page.getByRole('dialog',{name:'Procédure terminée'})).toHaveCount(0);
  await result.getByRole('button',{name:'Examiner les fichiers restants',exact:true}).click();
  await expect(result).toContainText('Cela ne prouve pas l’absence de tous les résidus.');
});

test('le texte agrandi persiste sans débordement dans une petite fenêtre',async({page})=>{
  await page.setViewportSize({width:900,height:650});
  await page.goto('/');
  await page.getByRole('button',{name:'Paramètres',exact:true}).click();
  await page.getByRole('combobox',{name:'Taille du texte',exact:true}).selectOption('150');
  await expect.poll(()=>page.locator('html').evaluate(element=>getComputedStyle(element).fontSize)).toBe('21px');
  await page.screenshot({path:'/tmp/atlas-text150-settings.png',fullPage:true});
  await page.reload();
  await expect.poll(()=>page.locator('html').evaluate(element=>getComputedStyle(element).fontSize)).toBe('21px');
  for(const section of ['Paramètres','Aide','Nettoyage']){
    await page.getByRole('button',{name:section,exact:true}).click();
    expect(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1)).toBe(true);
  }
});

test('la restauration exige une confirmation et décrit les fichiers restaurés',async({page})=>{
  await installNativeFixture(page,{recoveryFixture:true});
  await page.goto('/');
  await page.getByRole('button',{name:'Historique et rapports',exact:true}).click();
  await page.getByRole('button',{name:'Restaurer',exact:true}).click();
  const confirmation=page.getByRole('dialog',{name:'Retrouver vos fichiers'});
  await expect(confirmation).toBeVisible();
  await expect(confirmation).toContainText(files[0].path);
  await expect(confirmation).toContainText('Aucun fichier déjà présent ne sera remplacé.');
  await page.screenshot({path:'/tmp/atlas-restore-test.png'});
  expect((await nativeCalls(page)).filter(call=>call.command==='restore_quarantine')).toHaveLength(0);
  await confirmation.getByRole('button',{name:'Annuler',exact:true}).click();
  expect((await nativeCalls(page)).filter(call=>call.command==='restore_quarantine')).toHaveLength(0);
  await page.getByRole('button',{name:'Restaurer',exact:true}).click();
  await page.getByRole('dialog',{name:'Retrouver vos fichiers'}).getByRole('button',{name:'Restaurer les fichiers vérifiés',exact:true}).click();
  const report=page.getByRole('dialog',{name:'Rapport de restauration'});
  await expect(report).toBeVisible();
  await expect(report).toContainText('Restauré');
  await expect(report).toContainText('0 o');
  expect((await nativeCalls(page)).filter(call=>call.command==='restore_quarantine')).toHaveLength(1);
  await report.getByRole('button',{name:'Terminer',exact:true}).click();
  await expect(page.getByRole('button',{name:'Restaurer',exact:true})).toBeDisabled();
});

test('les nouveaux parcours restent accessibles dans les deux thèmes',async({page})=>{
  await installFinishTransport(page);
  for(const theme of ['Sombre','Clair']){
    await page.getByRole('button',{name:'Paramètres',exact:true}).click();
    await page.getByRole('radio',{name:theme,exact:true}).check();
    for(const section of ['Nettoyage','Applications','Historique et rapports']){
      await page.getByRole('button',{name:section,exact:true}).click();
      const title=({'Nettoyage':'Faire de la place, avec discernement.','Applications':'Vos applications, simplement.','Historique et rapports':'Le fil de vos analyses.'} as Record<string,string>)[section];
      await expect(page.getByRole('heading',{name:title,exact:true})).toBeVisible();
      if(section==='Nettoyage')await expect(page.getByRole('checkbox',{name:`Examiner ${files[0].path}`,exact:true})).toBeVisible();
      if(section==='Applications')await expect(page.getByRole('button',{name:'Désinstaller',exact:true})).toBeVisible();
      await expect.poll(()=>page.locator('#main-content > div').evaluate(element=>getComputedStyle(element).opacity)).toBe('1');
      const results=await new AxeBuilder({page}).withTags(['wcag2a','wcag2aa','wcag21aa','wcag22aa']).analyze();
      expect(results.violations.filter(item=>item.impact==='critical'||item.impact==='serious'),JSON.stringify(results.violations,null,2)).toEqual([]);
    }
    await page.getByRole('button',{name:'Applications',exact:true}).click();
    await page.getByRole('button',{name:'Désinstaller',exact:true}).click();
    await expect(page.getByRole('dialog',{name:'Avant de désinstaller'})).toBeVisible();
    await expect.poll(()=>page.locator('#main-content > div').evaluate(element=>getComputedStyle(element).opacity)).toBe('1');
    const results=await new AxeBuilder({page}).withTags(['wcag2a','wcag2aa','wcag21aa','wcag22aa']).analyze();
    expect(results.violations.filter(item=>item.impact==='critical'||item.impact==='serious'),JSON.stringify(results.violations,null,2)).toEqual([]);
    await page.getByRole('dialog',{name:'Avant de désinstaller'}).getByRole('button',{name:'Annuler',exact:true}).click();
  }
});

test('les informations matérielles sont lues sur demande et les valeurs absentes restent inconnues',async({page})=>{
  await installNativeFixture(page);
  await page.goto('/');
  await page.getByRole('button',{name:'Mes volumes',exact:true}).click();
  const panel=page.locator('section').filter({has:page.getByRole('heading',{name:'État des disques physiques',exact:true})});
  await expect(panel.getByRole('button',{name:'Consulter',exact:true})).toBeVisible();
  expect((await nativeCalls(page)).filter(call=>call.command==='hardware_health')).toHaveLength(0);
  await panel.getByRole('button',{name:'Consulter',exact:true}).click();
  await expect(panel.getByRole('heading',{name:'Disque physique isolé de test',exact:true})).toBeVisible();
  expect((await nativeCalls(page)).filter(call=>call.command==='hardware_health')).toHaveLength(1);
  await expect(panel.locator('dd')).toHaveCount(6);
  await expect(panel.locator('dd').filter({hasText:'Non disponible'})).toHaveCount(6);
  await expect(panel).toContainText('Le pilote isolé de test ne fournit pas les compteurs matériels.');
  await expect(panel).not.toContainText('100 %');
  await expect(panel).not.toContainText('0 °C');
});

test('l’arrêt de restauration conserve les résultats partiels et les fichiers restants',async({page})=>{
  await installNativeFixture(page,{recoveryFixture:true,delayedRestore:true});
  await page.goto('/');
  await page.getByRole('button',{name:'Historique et rapports',exact:true}).click();
  await page.getByRole('button',{name:'Restaurer',exact:true}).click();
  const confirmation=page.getByRole('dialog',{name:'Retrouver vos fichiers'});
  await confirmation.getByRole('button',{name:'Restaurer les fichiers vérifiés',exact:true}).click();
  await expect(confirmation).toContainText('Les fichiers déjà restaurés restent à leur emplacement.');
  await confirmation.getByRole('button',{name:'Arrêter les prochains déplacements',exact:true}).click();
  await expect(confirmation).toContainText('Arrêt demandé.');
  await expect(confirmation.getByRole('button',{name:'Arrêter les prochains déplacements',exact:true})).toBeDisabled();
  expect((await nativeCalls(page)).filter(call=>call.command==='cancel_recovery')).toHaveLength(1);
  await page.evaluate(()=>(window as unknown as {__ATLAS_TEST_RELEASE_RESTORE__:()=>void}).__ATLAS_TEST_RELEASE_RESTORE__());
  const report=page.getByRole('dialog',{name:'Rapport de restauration'});
  await expect(report).toContainText('Partielle. Ce rapport décrit le résultat de chaque élément.');
  await expect(report).toContainText('conservé en quarantaine');
  await expect(report).toContainText('Arrêt demandé avant le déplacement.');
  await expect(report).not.toContainText('Terminée.');
});
