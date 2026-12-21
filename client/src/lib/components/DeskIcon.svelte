<script lang="ts">
  const paths = {
    screen: "M4 4h16a1 1 0 0 1 1 1v11H3V5a1 1 0 0 1 1-1ZM12 16v4m-4 0h8",
    ssh: "m5 6 6 6-6 6m8 0h6",
    history: "M3 11a9 9 0 1 1 2 7M3 5v6h6m3-4v6l4 2",
    settings: "M3 6h6m4 0h8M3 12h11m4 0h3M3 18h3m4 0h11M9 6a2 2 0 1 0 4 0 2 2 0 1 0-4 0m5 6a2 2 0 1 0 4 0 2 2 0 1 0-4 0m-8 6a2 2 0 1 0 4 0 2 2 0 1 0-4 0",
    shield: "M12 2 3.5 6v5q0 7 8.5 11 8.5-4 8.5-11V6ZM8 12l3 3 5-6",
    link: "M9 15l6-6m-4 7-3 3a4.3 4.3 0 0 1-6-6l4-4a4 4 0 0 1 5-1m2 0 3-3a4.3 4.3 0 0 1 6 6l-4 4a4 4 0 0 1-5 1",
    code: "m8 7-5 5 5 5m8-10 5 5-5 5M14 4l-4 16",
    refresh: "M20 10a8 8 0 1 0-1 7M20 4v6h-6",
    camera: "M3 7h4l2-3h6l2 3h4v13H3ZM8 13a4 4 0 1 0 8 0 4 4 0 1 0-8 0",
    copy: "M8 8h12v13H8zM4 16V3h11",
    more: "M5 11a1 1 0 1 0 0 2 1 1 0 1 0 0-2m7 0a1 1 0 1 0 0 2 1 1 0 1 0 0-2m7 0a1 1 0 1 0 0 2 1 1 0 1 0 0-2",
    folder: "M3 5h7l2 2h9v12H3zM3 10h18",
  };
  let { name, size = 16 }: { name: keyof typeof paths; size?: number } = $props();
</script>
<svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
  stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d={paths[name]}/></svg>
<style>svg { flex: none; }</style>
