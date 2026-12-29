import { expect, test } from 'playwright/test';
import { readFileSync } from 'node:fs';

type Lesson = { id: string; title: string; seconds: number; steps: { caption: string; start: number }[] };
type Chapter = { id: string; title: string; about: string; lessons: Lesson[] };
const course: { release: string; featured: string[]; chapters: Chapter[] } =
  JSON.parse(readFileSync(new URL('../src/data/course.json', import.meta.url), 'utf8'));
const lessons = course.chapters.flatMap(chapter => chapter.lessons);

test('course page lists every lesson and finds lessons by the words of their chapter', async ({ page }) => {
  await page.goto('/course/');
  await expect(page.locator('.lesson')).toHaveCount(lessons.length);
  await expect(page.locator('.poster')).toHaveCount(course.featured.length);
  const search = page.getByRole('searchbox', { name: 'Search lessons' });
  await search.fill('Simulink');
  const models = course.chapters.filter(chapter => chapter.about.includes('Simulink')).flatMap(chapter => chapter.lessons);
  expect(models.length).toBeGreaterThan(20);
  for (const lesson of [models[0], models.at(-1)!]) await expect(page.getByRole('link', { name: lesson.title, exact: true })).toBeVisible();
  await expect(page.locator('.featured')).toBeHidden();
  await search.fill('nothing has this word');
  await expect(page.getByRole('status')).toHaveText('No lesson found. Try another word.');
  await page.getByRole('button', { name: 'Clear' }).click();
  await expect(page.locator('.lesson:visible')).toHaveCount(lessons.length);
});

test('every lesson has its page, preview picture and subtitles', async ({ request }) => {
  for (const lesson of lessons) {
    const html = await (await request.get(`/course/${lesson.id}/`)).text();
    expect(html, lesson.id).toContain(`/releases/download/${course.release}/${lesson.id}.mp4`);
    const subtitles = await request.get(`/media/course/${lesson.id}.vtt`);
    expect(await subtitles.text(), lesson.id).toMatch(/^WEBVTT/);
    for (const size of ['', '-small']) expect((await request.head(`/media/course/${lesson.id}${size}.webp`)).status(), lesson.id).toBe(200);
  }
});

test('a step moves the film to its place', async ({ page }) => {
  await page.route('**/releases/download/**', route => route.abort());
  const lesson = lessons[0];
  await page.goto(`/course/${lesson.id}/`);
  await page.locator('.steps button').nth(2).click();
  // Without the film the player keeps the place it has to start from.
  expect(await page.locator('#film').evaluate((film: HTMLVideoElement) => film.currentTime)).toBeCloseTo(lesson.steps[2].start, 1);
});
