<script lang="ts">
  let { web = false }: { web?: boolean } = $props();
</script>

<svg viewBox="0 0 32 32" fill="none" aria-hidden="true">
  <rect width="32" height="32" rx="9" fill="currentColor" />
  <path d="m8 10 6 6-6 6m9 0h4" stroke="var(--theme-inverse)" stroke-width="2.6"
    stroke-linecap="round" stroke-linejoin="round" />
  <circle cx="22" cy="10" r="2.4" fill="var(--theme-inverse)" />
</svg>
灵控<span>{web ? "Web 控制台" : "LingKong"}</span>

<style>
  svg { width: var(--brand-size, 28px); flex: none; color: var(--theme-primary); }
  span { font-weight: 500; font-size: 12px; color: var(--text-muted); }
  @media (max-width: 1050px) { :global(header) span { display: none; } }
</style>
