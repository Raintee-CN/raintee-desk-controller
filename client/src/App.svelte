<script lang="ts">
  import ShareNotice from "./lib/components/ShareNotice.svelte";
  import OverlayHUD from "./lib/OverlayHUD.svelte";
  import Workbench from "./lib/Workbench.svelte";

  const params = new URLSearchParams(window.location.search);
  const isOverlay = params.get("view") === "overlay" || window.location.hash === "#overlay";
</script>

{#if params.get("view") === "share"}
  <ShareNotice />
{:else if isOverlay}
  <OverlayHUD />
{:else}
  <Workbench />
{/if}
