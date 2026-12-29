import course from '../data/course.json' with { type: 'json' };

// The films are too large for Git: they are files of a release, everything else is part of the site.
const github = 'https://github.com/leoom-labs/matrust';
const films = `${github}/releases/download/${course.release}`;

export const clock = (seconds: number) => {
  const whole = Math.round(seconds);
  return Math.floor(whole / 60) + ':' + String(whole % 60).padStart(2, '0');
};

export const { recorded, needs } = course;
export const kit = `${github}/tree/main/training`;

export const chapters = course.chapters.filter(chapter => chapter.lessons.length).map(chapter => ({
  ...chapter,
  lessons: chapter.lessons.map(lesson => ({
    ...lesson,
    chapter: { id: chapter.id, title: chapter.title },
    href: `/course/${lesson.id}/`,
    film: `${films}/${lesson.id}.mp4`,
    media: `/media/course/${lesson.id}`,
    duration: clock(lesson.seconds),
    kit: `${kit}/${lesson.id}`,
    start: lesson.files.filter(file => file.startsWith('start/')).length,
  })),
}));

export const lessons = chapters.flatMap(chapter => chapter.lessons);
export type Lesson = (typeof lessons)[number];
export const featured = course.featured.flatMap(id => lessons.find(lesson => lesson.id === id) ?? []);
export const minutes = Math.round(lessons.reduce((sum, lesson) => sum + lesson.seconds, 0) / 60);
