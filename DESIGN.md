---
name: PTS Desktop
description: Правила дизайна лендинга PTS и интерфейса Desktop с темами «Классика», «Орбита» и «Афиша».
colors:
  accent: '#59439a'
  paper: '#f7f6f2'
  ink: '#262335'
  rule: '#d5d1da'
  overdue: '#a02e43'
  landing-background: '#141c29'
  landing-dark-panel: '#131d2b'
  landing-service: '#152f45'
  landing-text: '#ccebf8'
  landing-accent: '#ffefb0'
---

# Дизайн PTS Desktop

<!-- impeccable:design-map -->
Name: PTS Desktop
Colors: primary: accent #59439a
Map: apps/desktop/src/tokens.css
Map: apps/desktop/src/CardChoice.tsx
Map: apps/desktop/src/PlannedDates.tsx
Map: apps/desktop/src/RecurrenceSettings.tsx
Map: apps/desktop/src/AfishaBanner.tsx
Map: site/src/landing.css
Map: site/src/Diagram.jsx
Map: site/src/floating.css
Map: site/src/GpuDemo.jsx
Map: site/src/gpu-demo.css
Map: site/src/AgentDemo.jsx
Map: site/src/agent-demo.css
Map: site/src/Features.jsx
Full: .impeccable/design-full.md (read a section when you need its detail)

## Лендинг PTS

- Фон страницы и заливка сервисов в мембранах используют отдельные цвета. Бледно-жёлтый обозначает выбор, фокус и активный сигнал. [Токены лендинга](site/src/landing.css)
- У выбранной кнопки числа серверов тёмно-синяя заливка, жёлтый текст и полная жёлтая обводка. Осциллограф Shared GPU и панель «Модуль AGENTS.md» используют тот же тёмно-синий. [Правила трёх демонстраций](.impeccable/design-full.md#сайт-pts)
- В Shared GPU нижний статус белый, а полоска слева совпадает с высотой текста. Пульт сохраняет одну высоту при переключении Shared и Default. При ширине до 340 px счётчик находится под сообщением. [Стили пульта](site/src/gpu-demo.css)
