fn render_needs(needs: &mut RenderNeeds) {
    if mod_strikeforce::has_world_objects() {
        needs.world_depth = true;
    }
}
