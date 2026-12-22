import { expect, test } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';
import { installNativeFixture, nativeCalls, volumes } from './native-fixture';

test('le navigateur explique ses limites sans inventer de volumes', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Votre stockage, en toute clarté.' })).toBeVisible();
  await expect(page.getByText('L’application desktop est nécessaire pour analyser vos disques.')).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Volume sélectionné' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Analyser', exact: true })).toBeDisabled();
  await expect(page.getByText('Volume de test C')).toHaveCount(0);
  await page.screenshot({ path: '/tmp/atlas-dashboard-web.png', fullPage: true });
});

test('les préférences de thème et de présentation persistent', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Paramètres', exact: true }).click();
  await page.getByRole('radio', { name: 'Clair', exact: true }).check();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  await page.getByRole('switch', { name: 'Mode avancé', exact: true }).check();
  await page.getByRole('switch', { name: 'Réduire les animations', exact: true }).check();
  await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
  await page.getByRole('button', { name: 'Paramètres', exact: true }).click();
  await expect(page.getByRole('switch', { name: 'Mode avancé', exact: true })).toBeChecked();
});

test('la découverte garde le focus et Échap le rend au bouton', async ({ page }) => {
  await page.goto('/');
  const trigger = page.getByRole('button', { name: 'Découvrir ATLAS', exact: true });
  await trigger.click();
  const dialog = page.getByRole('dialog', { name: 'Découvrir ATLAS' });
  await expect(dialog).toBeVisible();
  for (let index = 0; index < 8; index++) {
    await page.keyboard.press('Tab');
    expect(await dialog.evaluate(element => element.contains(document.activeElement))).toBe(true);
  }
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toBeFocused();
  await page.keyboard.press('Control+k');
  await expect(page.getByRole('textbox', { name: 'Rechercher dans l’analyse du volume sélectionné' })).toBeFocused();
});

test('une analyse cible seulement le volume sélectionné', async ({ page }) => {
  await installNativeFixture(page);
  await page.goto('/');
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toBeVisible();
  await page.screenshot({ path: '/tmp/atlas-dashboard-test.png', fullPage: true });
  await page.getByRole('combobox', { name: 'Volume sélectionné' }).selectOption(volumes[1].id);
  await page.getByRole('button', { name: 'Analyser', exact: true }).click();
  await expect(page.getByText('Analyse terminée. Vos fichiers n’ont pas été modifiés.')).toBeVisible();
  const scanCalls = (await nativeCalls(page)).filter(call => call.command === 'start_scan');
  expect(scanCalls).toHaveLength(1);
  expect(scanCalls[0].args).toMatchObject({ volumeId: volumes[1].id, root: volumes[1].mountPoint });
});

test('changer de volume remplace les résultats de l’explorateur', async ({ page }) => {
  await installNativeFixture(page);
  await page.goto('/');
  await page.getByRole('button', { name: 'Tous les fichiers', exact: true }).click();
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toBeVisible();
  await expect(page.getByText('uniquement-D.txt', { exact: true })).toHaveCount(0);
  await page.getByRole('combobox', { name: 'Volume sélectionné' }).selectOption(volumes[1].id);
  await expect(page.getByText('uniquement-D.txt', { exact: true })).toBeVisible();
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toHaveCount(0);
  await expect.poll(async () => (await nativeCalls(page)).some(call => call.command === 'query_entries' && call.args.scanId === 'fixture-scan-' + volumes[1].id)).toBe(true);
});

test('la carte évite de compter un dossier et ses descendants ensemble', async ({ page }) => {
  await installNativeFixture(page, { hierarchicalFiles: true });
  await page.goto('/');
  await page.getByRole('button', { name: 'Tous les fichiers', exact: true }).click();
  const map = page.getByRole('button', { name: 'Carte de stockage', exact: true });
  const search = page.getByRole('textbox', { name: 'Filtrer les fichiers par nom ou chemin' });
  await expect(page.getByText('captures', { exact: true })).toBeVisible();
  await expect(page.getByText('captures-video.mp4', { exact: true })).toHaveCount(0);
  await map.click();
  await expect(page.locator('.treemap-tile')).toHaveCount(2);

  await search.fill('captures');
  await expect(map).toBeDisabled();
  await expect(page.locator('.treemap')).toHaveCount(0);
  await expect(page.getByText('captures', { exact: true })).toBeVisible();
  await expect(page.getByText('captures-video.mp4', { exact: true })).toBeVisible();
  await expect(page.getByText('La recherche peut afficher un dossier et ses fichiers ensemble.', { exact: false })).toBeVisible();

  await search.clear();
  await page.getByRole('combobox', { name: 'Taille minimale' }).selectOption('1000000000');
  await expect(map).toBeDisabled();
  await expect(page.getByText('captures', { exact: true })).toBeVisible();
  await expect(page.getByText('captures-video.mp4', { exact: true })).toBeVisible();
  await page.getByRole('combobox', { name: 'Filtrer par catégorie' }).selectOption('videos');
  await expect(map).toBeEnabled();
  await expect(page.locator('.treemap-tile')).toHaveCount(1);
  await expect(page.getByText('captures', { exact: true })).toHaveCount(0);

  await page.getByRole('combobox', { name: 'Filtrer par catégorie' }).selectOption('');
  await page.getByRole('combobox', { name: 'Taille minimale' }).selectOption('0');
  await search.fill('   ');
  await expect(map).toBeEnabled();
  await expect(page.locator('.treemap-tile')).toHaveCount(2);
  await expect(page.getByText('captures-video.mp4', { exact: true })).toHaveCount(0);
  const calls = (await nativeCalls(page)).filter(call => call.command === 'query_entries');
  expect(calls.at(-1)?.args.query).toMatchObject({ parent: volumes[0].mountPoint });
  expect((calls.at(-1)?.args.query as { text?: string }).text).toBeUndefined();
});

test('une explication de graphique est consultable sans souris', async ({ page }) => {
  await installNativeFixture(page);
  await page.goto('/');
  const help = page.getByRole('button', { name: 'Comprendre', exact: true });
  await help.focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('tooltip')).toContainText('fichiers accessibles');
  await expect(help).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('tooltip')).toHaveCount(0);
  await expect(help).toBeFocused();
});

test('le moteur bloqué permet un aperçu sans déplacer un fichier', async ({ page }) => {
  await installNativeFixture(page);
  await page.goto('/');
  await page.getByText('uniquement-C.txt', { exact: true }).click();
  await page.getByRole('dialog', { name: 'uniquement-C.txt', exact: true }).getByRole('button', { name: 'Examiner la mise en quarantaine' }).click();
  const review = page.getByRole('dialog', { name: 'Vérifier votre sélection' });
  await expect(review).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(1);
  await expect(review.getByRole('button', { name: 'Confirmer la mise en quarantaine' })).toBeDisabled();
  await expect(review).toContainText('Protection contre les courses de chemins non validée.');
  await review.getByRole('button', { name: 'Annuler', exact: true }).click();
  await expect(review).toHaveCount(0);
  expect((await nativeCalls(page)).filter(call => call.command === 'quarantine')).toHaveLength(0);
});

test('une recherche de doublons arrêtée ne promet pas leur absence', async ({ page }) => {
  await installNativeFixture(page, { cancelledDuplicates: true });
  await page.goto('/');
  await page.getByRole('button', { name: 'Doublons', exact: true }).click();
  await page.getByRole('button', { name: 'Rechercher les doublons', exact: true }).click();
  await expect(page.getByText('La recherche a été arrêtée.', { exact: false })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Aucun groupe confirmé dans les fichiers comparés' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Aucun doublon détecté dans les fichiers comparés' })).toHaveCount(0);
});

test('un échec natif reste visible et ne devient pas une réussite', async ({ page }) => {
  await installNativeFixture(page, { scanError: 'Accès refusé à la racine de test.' });
  await page.goto('/');
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Analyser', exact: true }).click();
  await expect(page.getByRole('alert').filter({ hasText: 'Accès refusé à la racine de test.' })).toBeVisible();
  await expect(page.getByText('Analyse terminée. Vos fichiers n’ont pas été modifiés.')).toHaveCount(0);
  await expect(page.getByText('Cette analyse est incomplète.', { exact: false })).toBeVisible();
  await expect(page.getByText('7 fichiers examinés.', { exact: false })).toBeVisible();
  await expect(page.getByText('partiel-C-7.txt', { exact: true })).toBeVisible();
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: 'Tous les fichiers', exact: true }).click();
  await expect(page.getByText('Ces résultats proviennent d’une analyse partielle.', { exact: false })).toBeVisible();
  await expect(page.getByText('partiel-C-7.txt', { exact: true })).toBeVisible();
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toHaveCount(0);
  const calls = (await nativeCalls(page)).filter(call => call.command === 'query_entries');
  expect(calls.at(-1)?.args.scanId).toBe('fixture-scan-' + volumes[0].id + '-failed');
});

test('une navigation pendant l’analyse ne mélange pas les volumes', async ({ page }) => {
  await installNativeFixture(page, { delayedScan: true });
  await page.goto('/');
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Analyser', exact: true }).click();
  await expect(page.getByText('Analyse de Volume de test C', { exact: true })).toBeVisible();
  const otherVolume = page.locator('article').filter({ hasText: 'Volume de test D' }).getByRole('button', { name: 'Explorer ce volume' });
  if (await otherVolume.isEnabled()) await otherVolume.click();
  const selectedVolume = await page.getByRole('combobox', { name: 'Volume sélectionné' }).inputValue();
  await page.evaluate(() => (window as unknown as { __ATLAS_TEST_RELEASE_SCAN__: () => void }).__ATLAS_TEST_RELEASE_SCAN__());
  await expect(page.getByText('Analyse terminée. Vos fichiers n’ont pas été modifiés.')).toBeVisible();
  await page.getByRole('button', { name: 'Tous les fichiers', exact: true }).click();
  const expectedName = selectedVolume === volumes[0].id ? 'uniquement-C.txt' : 'uniquement-D.txt';
  const unexpectedName = selectedVolume === volumes[0].id ? 'uniquement-D.txt' : 'uniquement-C.txt';
  await expect(page.getByText(expectedName, { exact: true })).toBeVisible();
  await expect(page.getByText(unexpectedName, { exact: true })).toHaveCount(0);
});

test('une ancienne requête de snapshot ne remplace pas la nouvelle analyse', async ({ page }) => {
  await installNativeFixture(page, { delayedLatest: true, freshScan: true });
  await page.goto('/');
  await page.getByRole('button', { name: 'Analyser', exact: true }).click();
  await expect(page.getByText('nouveau-C.txt', { exact: true })).toBeVisible();
  await page.evaluate(() => (window as unknown as { __ATLAS_TEST_RELEASE_LATEST__: () => void }).__ATLAS_TEST_RELEASE_LATEST__());
  await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await expect(page.getByText('nouveau-C.txt', { exact: true })).toBeVisible();
  await expect(page.getByText('uniquement-C.txt', { exact: true })).toHaveCount(0);
});

test('les thèmes ne présentent pas de violations axe critiques ou sérieuses', async ({ page }) => {
  await page.goto('/');
  for (const theme of ['Sombre', 'Clair']) {
    await page.getByRole('button', { name: 'Paramètres', exact: true }).click();
    await page.getByRole('radio', { name: theme, exact: true }).check();
    for (const section of ['Vue d’ensemble', 'Paramètres', 'Aide']) {
      await page.getByRole('button', { name: section, exact: true }).click();
      await page.waitForTimeout(250);
      const results = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']).analyze();
      expect(results.violations.filter(item => item.impact === 'critical' || item.impact === 'serious'), JSON.stringify(results.violations, null, 2)).toEqual([]);
    }
  }
});

test('les pages restent lisibles dans une petite fenêtre', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 650 });
  await page.goto('/');
  for (const theme of ['Sombre', 'Clair']) {
    await page.getByRole('button', { name: 'Paramètres', exact: true }).click();
    await page.getByRole('radio', { name: theme, exact: true }).check();
    for (const section of ['Vue d’ensemble', 'Mes volumes', 'Tous les fichiers', 'Paramètres', 'Aide']) {
      await page.getByRole('button', { name: section, exact: true }).click();
      await expect(page.getByRole('main')).toBeVisible();
      await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(0);
      await page.waitForTimeout(250);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1)).toBe(true);
      if (section === 'Vue d’ensemble') {
        await page.screenshot({ path: `/tmp/atlas-small-${theme === 'Sombre' ? 'dark' : 'light'}.png` });
        await page.evaluate(() => window.scrollTo({ top: 400, behavior: 'instant' }));
        await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(0);
        const selector = page.getByRole('combobox', { name: 'Volume sélectionné' });
        const selectorBounds = await selector.boundingBox();
        const topbarBounds = await page.locator('.topbar').boundingBox();
        const toolbarBounds = await page.locator('.volume-toolbar').boundingBox();
        expect(selectorBounds).not.toBeNull();
        expect(selectorBounds!.y).toBeGreaterThanOrEqual(0);
        expect(selectorBounds!.y + selectorBounds!.height).toBeLessThanOrEqual(650);
        expect(toolbarBounds!.y).toBeGreaterThanOrEqual(topbarBounds!.y + topbarBounds!.height);
        expect(await selector.evaluate(element => {
          const bounds = element.getBoundingClientRect();
          const hit = document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
          return hit === element || Boolean(hit && element.contains(hit));
        })).toBe(true);
        await page.screenshot({ path: `/tmp/atlas-small-scrolled-${theme === 'Sombre' ? 'dark' : 'light'}.png` });
        await page.getByRole('button', { name: 'Tous les fichiers', exact: true }).click();
        await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(0);
        await expect(page.getByRole('heading', { name: 'Une place pour chaque fichier.' })).toBeVisible();
      }
    }
  }
});
