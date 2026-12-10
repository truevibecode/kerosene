#[path = "winres.rs"] mod winres;

fn main() {
   winres::embed(
      winres::Kind::Dll,
      "kerosene.dll",
      "Kerosene runtime for Discord Phoenix",
      None,
   );
}
