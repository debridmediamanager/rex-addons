/// <reference path="../../types/rex-addons.d.ts" />

const styles = [
  {"group": "Animation", "name": "Anime", "prompt": "Japanese anime film, crisp ink contours, cel shadows, luminous painted skies"},
  {"group": "Animation", "name": "Classic Disney", "prompt": "classic Disney fairy-tale animation, expressive hand-drawn characters, flowing lines, soft watercolor backgrounds"},
  {"group": "Animation", "name": "Disney 3D", "prompt": "modern Disney 3D animation, expressive sculpted characters, rich fabrics, warm rim lighting"},
  {"group": "Animation", "name": "90s anime", "prompt": "1990s anime OVA, sharp ink lines, dramatic backlight, analog cel grain"},
  {"group": "Animation", "name": "Claymation", "prompt": "handmade stop-motion clay figures, fingerprint textures, miniature sets and practical lighting"},
  {"group": "Animation", "name": "Paper cutout", "prompt": "layered paper cutout animation, crisp silhouettes, tactile paper fibers and real cast shadows"},
  {"group": "Print & illustration", "name": "Comic book", "prompt": "vintage superhero comic cover, bold black inks, Ben-Day dots, limited primary colors"},
  {"group": "Print & illustration", "name": "Manga", "prompt": "black and white manga splash page, flowing brush ink, fine screentones, dynamic speed lines"},
  {"group": "Print & illustration", "name": "Art Deco", "prompt": "Art Deco lithograph, fan shapes, metallic gold on deep emerald, clean geometric silhouettes"},
  {"group": "Print & illustration", "name": "Art Nouveau", "prompt": "Art Nouveau illustration, sinuous botanical borders, muted jewel tones and gold leaf"},
  {"group": "Print & illustration", "name": "Stained glass", "prompt": "stained glass window, rich translucent jewel colors divided by black lead lines, shafts of sunlight"},
  {"group": "Print & illustration", "name": "Linocut", "prompt": "bold linocut, carved hatching, rough black ink, vermilion and cream paper"},
  {"group": "Print & illustration", "name": "Watercolor", "prompt": "delicate watercolor and pen, loose pigment blooms and warm textured paper"},
  {"group": "Cinema & retro", "name": "Film noir", "prompt": "1940s film noir, high contrast silver gelatin photograph, deep chiaroscuro and hard slatted shadows"},
  {"group": "Cinema & retro", "name": "Cyberpunk", "prompt": "neon cyberpunk concept art, rainy night reflections, electric cyan and magenta edge lighting"},
  {"group": "Cinema & retro", "name": "Pixel art", "prompt": "16-bit pixel art, hand-placed square pixels, limited arcade palette, deliberate dithering"},
  {"group": "Cinema & retro", "name": "Retro sci-fi", "prompt": "1970s space opera paperback, airbrushed star fields, iridescent light and sweeping painted forms"},
  {"group": "Cinema & retro", "name": "Gothic horror", "prompt": "gothic horror oil painting, candlelit faces, velvet shadows, crimson accents, misty chiaroscuro"},
  {"group": "Essentials", "name": "Cinematic", "prompt": "cinematic, dramatic lighting, rich color grading"},
  {"group": "Essentials", "name": "Minimalist", "prompt": "minimalist, iconic geometric shapes, two-tone palette"},
  {"group": "Essentials", "name": "Illustrated", "prompt": "hand-painted gouache, expressive brushwork"},
  {"group": "Essentials", "name": "Retro VHS", "prompt": "retro 1980s VHS cover, airbrushed neon"},
  {"group": "Essentials", "name": "Japanese print", "prompt": "Japanese theatrical print, bold ink and paper textures"},
];

function labels(m, config) {
  const found = new Map();
  function rating(source, n, fallback) {
    if (n == null || !Number.isFinite(Number(n))) return;
    const provider = String(source || '')
      .split(':')[0]
      .toLowerCase();
    const name =
      { imdb: 'IMDb', themoviedb: 'TMDb', tmdb: 'TMDb', rottentomatoes: 'RT' }[provider] || fallback;
    const key = name === 'RT' ? (fallback.toLowerCase() === 'audience' ? 'RT Audience' : 'RT Critics') : name;
    found.set(key, key + ' ' + (name === 'RT' ? Math.round(n * 10) + '%' : Number(n).toFixed(1)));
  }
  if (config.ratings) {
    // rex may mirror the audience score in rating without a ratingImage.
    if (m.ratingImage || m.rating !== m.audienceRating) rating(m.ratingImage, m.rating, 'Rating');
    rating(m.audienceRatingImage, m.audienceRating, 'Audience');
    for (const r of m.Rating || []) rating(r.image, r.value, r.type || 'Rating');
  }
  if (config.formats) for (const b of m.badges) found.set(b, b);
  return [...found];
}

// The host owns the canvas, authenticated requests and confirmations. These
// callbacks only describe what the owner sees and what an AI request says.
/** @type {PosterAddon} */
export default {
  posterEditor({ config }) {
    return {
      styles,
      defaultStyle: config.style,
      limit: Math.max(1, Math.min(100, Math.trunc(config.batch) || 5)),
      batches: [
        { action: 'refresh', label: 'Refresh badges on managed posters' },
        { action: 'decorate', label: 'Add badges to existing artwork' },
        { action: 'missing', label: 'Generate missing artwork' },
        { action: 'all', label: 'Generate a matching set' },
      ],
    };
  },

  posterLayout(item, { config }) {
    return {
      title: (item.parentTitle || item.title || '').toUpperCase(),
      subtitle: String(item.parentTitle ? item.title : item.year || ''),
      badges: labels(item, config),
    };
  },

  posterPrompt({ style, restyle, item }) {
    if (restyle) {
      return 'Restyle the supplied poster as ' + style + '. Keep its composition, subjects, faces, poses, ' +
        'costumes, framing and setting recognizable. Remove lettering, credits, badges and logos. ' +
        'Portrait 2:3. Leave space below for the title.';
    }
    const genres = (item.Genre || []).map(g => g.tag || '').join(', ');
    const summary = Array.from(item.summary || '').slice(0, 900).join('');
    return 'Vertical 2:3 poster illustration, ' + style + '. ' +
      [item.parentTitle, item.title, item.year].join(' ') +
      '. No text or logos. Leave lower quarter open. ' + genres + '. ' + summary;
  },
};
