fn main() {
    let core = retrono_server::start_embedded();
    retrono_ui::run(core);
}
