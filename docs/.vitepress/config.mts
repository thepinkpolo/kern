import { defineConfig } from 'vitepress'

export default defineConfig({
  title: 'Kern',
  description:
    'Free, open-source, local-first universal runtime for AI coding agents: persistent project intelligence, policies, coordination and continuity across any harness.',
  base: '/kern/',
  cleanUrls: true,
  lastUpdated: false,
  themeConfig: {
    nav: [
      { text: 'Guide', link: '/guide/getting-started' },
      { text: 'Architecture', link: '/architecture' },
      { text: 'Compatibility', link: '/compatibility' },
      { text: 'Security', link: '/security-model' },
      { text: 'Backlog', link: '/backlog' }
    ],
    sidebar: [
      {
        text: 'Guide',
        items: [
          { text: 'Getting Started', link: '/guide/getting-started' },
          { text: 'Installation', link: '/guide/installation' },
          { text: 'CLI Reference', link: '/guide/cli' },
          { text: 'MCP Server', link: '/guide/mcp' },
          { text: 'Claude Code Integration', link: '/guide/claude-code' }
        ]
      },
      {
        text: 'Architecture',
        items: [
          { text: 'Overview', link: '/architecture' },
          { text: 'Harness Compatibility', link: '/compatibility' },
          { text: 'Security & Privacy', link: '/security-model' },
          { text: 'Dependency Evaluation', link: '/dependency-evaluation' },
          { text: 'Benchmarks & Token Accounting', link: '/benchmarks' },
          { text: 'Acceptance Criteria', link: '/acceptance' },
          { text: 'Testing Policy', link: '/testing-policy' },
          { text: 'Backlog', link: '/backlog' },
          { text: 'Roadmap', link: '/roadmap' },
          { text: 'Repository Plan', link: '/repository-plan' }
        ]
      },
      {
        text: 'Decisions',
        items: [
          { text: 'ADR Index', link: '/adr/' },
          { text: '0001 SQLite + FTS5', link: '/adr/0001-local-first-sqlite-fts5' },
          { text: '0002 Hook Protocol', link: '/adr/0002-universal-hook-protocol-and-capability-registry' },
          { text: '0003 Dependencies & Git', link: '/adr/0003-phase1-dependency-and-git-strategy' },
          { text: '0004 Dual-era MCP', link: '/adr/0004-dual-era-mcp-server-in-tree' },
          { text: '0005 Layout & Privacy', link: '/adr/0005-project-layout-and-privacy-separation' },
          { text: '0006 Policy Engine', link: '/adr/0006-deterministic-policy-engine' },
          { text: '0007 Naming & Distribution', link: '/adr/0007-naming-and-binary-distribution' }
        ]
      }
    ],
    socialLinks: [
      { icon: 'github', link: 'https://github.com/thepinkpolo/kern' }
    ],
    footer: {
      message: 'Released under the MIT License. Local-first, no telemetry.',
      copyright: 'Kern contributors'
    },
    outline: { level: [2, 3] }
  }
})
