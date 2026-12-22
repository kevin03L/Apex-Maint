// `sqlx::migrate!` compile les migrations dans le moteur : un fichier ajouté doit relancer la
// compilation, ce que Cargo ne devine pas seul.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
