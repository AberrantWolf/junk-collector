// Steps through the app shell that many journeys share: the five places,
// Settings sections, Activity, an entry's page and its tabs, and creating a
// collection.
import {expect} from './support/browser.mjs';

// Goes to one of the five sidebar places, opening the phone menu if needed.
export async function goToPlace(page,name){
 // On a narrow screen the Library pane covers the sidebar; leave it first.
 const back=page.getByRole('button',{name:'Back to results',exact:true});if(!await page.locator('.sidebar').isVisible()&&await back.isVisible())await back.click();
 await page.locator('.sidebar').waitFor();const menu=page.locator('.menu-toggle');
 if(await menu.isVisible()&&await menu.getAttribute('aria-expanded')!=='true')await menu.click();
 await page.getByRole('navigation',{name:'Places'}).getByRole('button',{name,exact:true}).click();
}
// Opens a Settings section by its label and returns its content region.
export async function settingsSection(page,label){
 await goToPlace(page,'Settings');
 await page.getByRole('navigation',{name:'Settings sections'}).getByRole('button',{name:label,exact:true}).click();
 // The section's page and a form inside it can share the name; the page holds both.
 const region=page.getByRole('region',{name:label,exact:true}).first();await region.waitFor();return region;
}
export async function openActivity(page){
 const section=await settingsSection(page,'Activity');
 await section.getByRole('button',{name:'Open Activity',exact:true}).click();
 const activity=page.getByRole('region',{name:'Activity workspace'});await activity.waitFor();return activity;
}
// Creates a collection from Settings → Collections; the app then opens it.
export async function createCollection(page,name,type){
 const section=await settingsSection(page,'Collections');
 await section.getByLabel('Collection name').fill(name);await section.getByLabel('Collection type').selectOption(type);
 await section.getByRole('button',{name:'Create collection',exact:true}).click();
 await expect(page.getByRole('heading',{name:'Library',exact:true})).toBeVisible();
 await expect(page.locator('.collection-scope summary')).toContainText(name);
}
// Opens an entry's page, by address or from the Library pane's Open button.
export async function openEntry(page,id,tab){
 if(id){await page.goto(new URL(`/entry/${id}${tab?'/'+tab:''}`,page.url()).href);}
 else await page.getByRole('region',{name:'Selected entry'}).getByRole('button',{name:'Open',exact:true}).click();
 await page.locator('h1#entry-title').waitFor();
 if(tab&&!id)await entryTab(page,tab);
 return page.locator('.entry-page');
}
export async function entryTab(page,label){
 const name=label[0].toUpperCase()+label.slice(1);
 await page.locator('nav.entry-tabs').getByRole('button',{name,exact:true}).click();
 const region=page.getByRole('region',{name,exact:true});await region.waitFor();return region;
}
// Opens the expert checks, closed by default at the bottom of the Files tab.
export async function openExpert(page){
 await entryTab(page,'files');const details=page.locator('details.entry-expert');await details.waitFor();
 if(!await details.evaluate(element=>element.open))await details.locator(':scope > summary').click();
 return details;
}
