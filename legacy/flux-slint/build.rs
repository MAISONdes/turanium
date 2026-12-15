fn main() {
    slint_build::compile("ui/bar.slint").expect("Slint arayüzü derlenemedi");

    // Exe simgesi ve sürüm bilgileri; tepsi simgesi de simge kaynağından (ID 1) okunur.
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("icons/icon.ico", "1");
    res.set("ProductName", "Flux");
    res.set("FileDescription", "Flux · Windows verimlilik aracı");
    res.compile().expect("Windows kaynakları derlenemedi");
}
