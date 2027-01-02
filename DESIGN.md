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
Map: site/src/editions.css
Map: site/src/Landing.jsx
Map: site/src/PhysicsField.jsx
Map: site/src/Diagram.jsx
Map: site/src/floating.css
Map: site/src/GpuDemo.jsx
Map: site/src/gpu-demo.css
Map: site/src/AgentDemo.jsx
Map: site/src/agent-demo.css
Map: site/src/Features.jsx
Full: .impeccable/design-full.md (read a section when you need its detail)

## Лендинг PTS

«Галерея» — основной лендинг PTS. Кнопка «Попробовать Desktop» ведёт к последнему демо. Закреплённая навигация открывает инструкцию по развёртыванию и документацию. [Стили лендинга](site/src/editions.css)

«Галерея» ставит название в вертикальную рамку. Четыре тезиса на первом экране ведут к демо плавными якорями. Прокрутка колесом мягко завершает шаг, при уменьшенном движении действует обычная прокрутка. За текстом движется геометрический фон с мягкой реакцией на указатель. Схема сервисов открывает демонстрации и сохраняет рамку при смене числа серверов. Лавандовый остаётся основным акцентом, абрикосовый `#ffc49e` выделяет выбор, фокус, наведение, сигналы и все рёбра фоновых фигур. Луч линз и волны в щелях Dozzle используют тот же цвет. В Dozzle текст слева от демо на широком экране и над ним на узком. Рёбра используют три абрикосовых оттенка.

[Холст](site/src/PhysicsField.jsx) реагирует на мышь и касание. При прокрутке рисунок плавно смещается и приглушается. В режиме уменьшенного движения геометрия статична, приглушение сохраняется.

Демонстрации стоят на общем фоне. [Палитра](site/src/edition-demo-palette.css) применяет акцент лендинга к кнопкам, очередям, сигналам и статусам. Крупная схема сохраняет читаемый масштаб и допускает горизонтальную прокрутку на телефоне. Desktop использует собственные темы.
