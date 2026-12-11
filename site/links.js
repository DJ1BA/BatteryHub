const owner = location.hostname.match(/^([a-z0-9-]+)\.github\.io$/i)?.[1];
const project = location.pathname.split('/')[1];

if (owner && /^[a-z0-9_.-]+$/i.test(project)) {
  const repository = `https://github.com/${owner}/${project}`;
  for (const link of document.querySelectorAll('[data-github]')) {
    link.href = repository + link.dataset.github;
  }
}
