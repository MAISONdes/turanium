# Ana öneri — Turanium

Turanium’u tek örneği Efendi Turan’a ait bir element olarak düşündüm. Koyu cam kristalin içinde, iki yana açılan turkuaz yüzeyler bir T oluşturuyor. T’nin ortasındaki çentiğe oturan kehribar çekirdek, bu elementin ayırt edici işareti. Gövdenin eğik kesimi kristalin alt kenarındaki açıyı tekrarlıyor.

## Renkler

- Dış hat ve cam yüzeyler — `#081322`, `#263C51`, `#091223`
- Turkuaz yüzeyler — `#88FFF1`, `#2EE6E6`, `#0086C2`
- Çekirdek — `#FFF2AD`, `#FFD879`, `#FF862F`

## Küçük boyutlar

16, 20 ve 24 pikselde ayrı bir çizim kullanılır. İnce kenarlar, ışık yansımaları ve renk geçişleri kalkar. Siyah zeminde dış hat seçilsin diye gövde açılır (`#1B354E`). T’nin kolları kalınlaşır (`#46F5EC`), çekirdek büyür ve tek renge iner (`#FFB441`). 32 ve 40 pikselde cam yüzeyler geri gelir. T ve çekirdek üzerindeki parlamalar 48, dış kenar parlamaları 64 pikselden başlar.

## Yeniden üretim

Python 3 ve Pillow 13 ile `python make_icon.py` çalıştırın. Betik SVG, ICO ve önizlemeyi kendi klasörüne yazar. Önizlemenin üst sırası beyaz, alt sırası siyah zemindir. Her iki sırada da simgeler ICO dosyasından gerçek piksel boyutlarında okunur.

`make_icon.py` writes `turanium.ico` here; copy it to `res/turanium.ico`, which the build embeds.
