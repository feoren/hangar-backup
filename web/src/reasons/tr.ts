import type { Sentences } from "../reason";

export const tr: Sentences = {
  silent:
    "Bilgisayardan on dakika boyunca ses çıkmadı, bu yüzden yedekleme bitirildi. Açık ve ağa bağlı olup olmadığını kontrol et.",
  server_stopped: "Sunucu yedeklemenin ortasında durdu. Yedeklemeyi yeniden başlat.",
  agent_stopped:
    "Bilgisayar ya da aracısı yedeklemenin ortasında durdu. Yedekleme kendiliğinden yeniden başlar.",
  hook_before_exit:
    "Yedekten önceki betik başarısız oldu, bu yüzden yedek yok. Bilgisayarda ona bir bak.",
  hook_after_exit:
    "Tüm dosyalar yedeklendi, ama yedekten sonraki betik başarısız oldu. Bilgisayarda ona bir bak. Bilgisayar kendiliğinden yeniden dener.",
  drive_moved:
    "Sürücünün harfi değişti, bu yüzden oradan hiçbir şey yedeklenmedi. Eski harfini geri ver ya da görevin klasörlerini değiştir.",
  drive_missing:
    "Sürücü bağlı değil, bu yüzden oradan hiçbir şey yedeklenmedi. Tak, bir sonraki yedeğe dahil olur.",
  cancelled: "Yedekleme iptal edildi.",
  server_unreachable:
    "Bilgisayar sunucuya ulaşamadı. Ağı ve sunucunun çalışıp çalışmadığını kontrol et.",
  run_rejected: "Sunucu tamamlanan yedeği kabul etmedi. Yedeklemeyi yeniden başlat.",
  agent_failed:
    "Bilgisayardaki aracıda bir şeyler ters gitti. Yeniden dene; tekrar olursa bilgisayarı yeniden başlat.",
  pattern_unusable:
    "Hariç tutulanlar için yazılan desenlerden biri kullanılamıyor. Görevde düzelt.",
  all_empty:
    "Seçilen klasörler boş, bu yüzden yeni bir yedek yok. Önce sürücünün bağlı olup olmadığını kontrol et. Dosyalar eksikse onları önceki bir yedekten geri al.",
  nothing_readable:
    "Seçilen klasörlerin hiçbiri tamamen okunamadı. Hâlâ yerinde olup olmadıklarını ve açılıp açılmadıklarını kontrol et.",
  image_unreadable: "Kalıbın kaynağı okunamadı. Hâlâ yerinde olup olmadığını kontrol et.",
  hook_before_failed:
    "Yedekten önceki betik sonuna kadar çalışmadı, bu yüzden yedek yok. Bilgisayarda ona bir bak.",
  hook_after_failed:
    "Tüm dosyalar yedeklendi, ama yedekten sonraki betik sonuna kadar çalışmadı. Bilgisayarda ona bir bak. Bilgisayar kendiliğinden yeniden dener.",
  hooks_unusable:
    "Betiklerin klasörü kullanılamıyor. Bilgisayarda bu klasöre kimlerin yazabildiğini kontrol et.",
  unknown_job: "Bilgisayar bu görevi henüz bilmiyor. Birazdan yeniden dene.",
  file_in_use: "Dosyayı başka bir program kullanıyor. Sonraki yedekten önce onu kapat.",
  file_unreadable: "Bu okunamadı. Bilgisayardaki izinleri kontrol et.",
  file_gone: "Bu, yedekleme sırasında kayboldu.",
  file_changed: "Dosya okunurken değişti. Yedekte en son okunan hali var.",
  file_too_large: "Dosya tek bir yedek için çok büyük.",
  file_in_cloud: "Dosya yalnızca bulutta. Yedeklenmesini istiyorsan bilgisayarda da sakla.",
  folder_changed:
    "Klasör okunurken değişti ya da kayboldu. Sürücünün hâlâ takılı olup olmadığını kontrol et.",
  link_not_followed:
    "Yol üzerinde başkalarının değiştirebileceği bir bağlantı var. Güvenlik için izlenmedi.",
  name_unusable:
    "Bir ad ya da bir bağlantının hedefi yedeğe kaydedilemiyor. Bilgisayarda yeniden adlandır.",
  name_reserved:
    "Bu ad geri yüklemeler için ayrılmıştır, içindeki hiçbir şey yedeklenmez. Klasör seninse yeniden adlandır.",
  path_excluded:
    "Bunu görevin kendisi hariç tutuyor. Hariç tutulanları değiştir ya da klasörü görevden çıkar.",
  path_is_link: "Bu yalnızca bir bağlantı, bu yüzden yalnızca o yedeklenir. Götürdüğü klasörü seç.",
  path_empty: "Burada yedeklenecek bir şey yok.",
  other_platform:
    "Bu dosyalar başka bir sistemden geliyor ve bu yere konamaz. Geri yüklenecekleri bir klasör seç.",
  target_unusable: "Klasör bu bilgisayarda geçerli değil. Başka bir tane seç.",
  restore_waits:
    "Önceki bir geri yükleme, başka bir programın kullandığı bir dosyayı bekliyor. O programı kapat.",
  ended_early: "Geri yükleme her şey dönmeden bitti. Kalanlar için yeniden başlat.",
  disk_full: "Sürücü dolu. Yer aç ve yeniden dene.",
  server_disk_full:
    "Sunucunun diski dolu. Orada yer aç, örneğin eski yedekleri silerek, ve yeniden yedekle.",
  backup_damaged: "Yedeğin bu bölümü sunucuda hasarlı. Başka bir yedekten al.",
  not_in_backup: "Bu, yedekte yok. Daha önceki bir yedeğe bak.",
  in_the_way: "Bu yerde zaten başka bir şey var. Onu taşı ya da başka bir klasöre geri yükle.",
  name_clash:
    "Yedekteki iki öğe burada aynı ada sahip olurdu. Onları farklı klasörlere geri yükle.",
  too_deep:
    "Klasörler bu sistem için çok derin iç içe geçmiş. Daha yukarıdaki bir klasöre geri yükle.",
  own_folder:
    "Bu yer yedekleme programına ait ve oraya hiçbir şey geri yüklenmez. Başka bir klasör seç.",
  write_failed: "Bu yazılamadı. İzinleri ve sürücüyü kontrol et.",
  link_other_platform: "Bu bağlantı başka bir sistemden geliyor ve burada hiçbir yere götürmüyor.",
  attributes_not_set: "Dosya geri geldi, ama sahibi, zamanı ya da öznitelikleri ayarlanamadı.",
  owner_not_kept:
    "Dosyalar geri geldi, ama sahipleri öncekinden farklı. Onları kimlerin açabildiğini kontrol et.",
  special_left_out:
    "Dosyalar geri geldi, ama sahibi ya da grubu olarak çalışma izni olmadan. Bir programın buna ihtiyacı varsa yeniden ver.",
  made_above: "Üstteki bir klasör eksikti ve oluşturuldu. Onu kimlerin açabildiğini kontrol et.",
  folder_open_to_all:
    "Bu bilgisayarda oturum açabilen herkes klasörü açabilir. Bunun uygun olup olmadığını kontrol et.",
  folder_of_another: "Klasör başka bir kullanıcıya ait. Bunun uygun olup olmadığını kontrol et.",
  trial_too_large: "Dosyalar bir deneme için çok fazla ya da çok büyük.",
  trial_not_possible: "Deneme yapılamadı. Bu, yedek hakkında bir şey söylemez.",
  trial_unproven:
    "Seçilen dosyaların hiçbiri bilgisayarda artık yedekteki gibi değil, bu yüzden karşılaştıracak bir şey yoktu. Neredeyse hiçbir şey değiştirmediğin halde bu sık oluyorsa bilgisayardaki dosyalara bak: Fidye yazılımları da onları değiştirir.",
  trial_unanswered: "Bilgisayar denemeye yanıt vermedi. Onu bir süre açık bırak.",
  no_space_for_trial: "Deneme için yeterli boş alan yok. Bilgisayarda biraz yer aç.",
  came_back_different:
    "Dosya yedekte olduğundan farklı geri geldi. Ayarlarda kayıtlı verileri denetlet.",
  image_target: "Kalıp bu yere yazılamıyor. Başka bir yer seç.",
  image_differs: "Yazılan, yedekteki ile aynı değil. Kalıbı bir kez daha geri yaz.",
  drive_removed:
    "Sürücü yedekleme sırasında çıkarıldı, bu yüzden yedek yok. Yeniden tak ve sonuna kadar takılı bırak.",
  path_missing:
    "Görevdeki bir klasör ya da dosya yerinde yok: sürücüsü bağlı değil ya da silinmiş veya adı değiştirilmiş. Göreve bir bak.",
  hook_after_owed:
    "Önceki bir yedekten sonraki betik henüz başarıyla bitmedi. Bilgisayarda ona bir bak. Bilgisayar kendiliğinden yeniden dener.",
  paused:
    "Bilgisayar çok uzun süre duraklatıldı, yedekleme bu kadar bekleyemedi. Duraklatmadan sonra kendiliğinden yapılır.",
  quota:
    "Bu bilgisayarın depolama sınırına ulaşıldı, bu yüzden yeni yedekleme başlamıyor. Sınırı bilgisayarın sayfasında yükselt veya eski yedekleri sil.",
  quota_reached:
    "Yedekleme bu bilgisayarın depolama sınırını aştığı için sonlandırıldı. Sınırı bilgisayarın sayfasında yükselt veya eski yedekleri sil.",
  stalled:
    "Bilgisayara ulaşılıyordu, ama saatlerce veri göndermedi, bu yüzden yedekleme sonlandırıldı. Yeni bir deneme işe yaramazsa bilgisayarı yeniden başlat.",
  update_unsigned:
    "Yeni sürümün üreticiden geldiği kanıtlanamadı, bu yüzden kurulmadı. Sunucuya bir sürümün özgün dosyalarını koy.",
  update_failed:
    "Yeni sürüm alınamadı veya yerleştirilemedi. Bilgisayar eskisiyle çalışmaya devam ediyor. Yeniden dene.",
  update_taken_back:
    "Yeni sürüm başlamadı veya sunucuya ulaşamadı, bu yüzden eskisi geri geldi. Yedeklemeler eskisi gibi sürüyor.",
  "detail.said": "İleti: {detail}",
  "detail.code": "Çıkış kodu: {detail}",
  "detail.drive": "Şimdi: {detail}",
  "detail.count": "Etkilenen: {detail}",
  "detail.file": "Dosya: {detail}",
  "detail.folder": "Klasör: {detail}",
  "detail.script": "Betik: {detail}",

  // Whole disks
  disk_missing: "Disk yok ya da başka birinden ayırt edilemiyor. Bağla ve yeniden dene.",
  disk_in_use: "Disk şu anda kullanılıyor. Ayır, onu kullanan programları kapat ve yeniden dene.",
  disk_system:
    "Sistem bu diskten çalışıyor, bu yüzden yazılmadı. Bunu yalnızca kurtarma belleği yapabilir.",
  disk_no_rights:
    "Bilgisayardaki programın diske erişim izni yok. Onu orada yeniden hizmet olarak kur.",
  disk_locked: "Diskteki bir sürücü BitLocker ile kilitli. Kilidini aç ve yeniden dene.",
  disk_partition_table: "Diskin bölüm tablosu hasarlı ve okunamıyor.",
  disk_unsupported: "Bu tür diskler desteklenmiyor.",
  disk_too_small: "Disk yedektekinden küçük. En az onun kadar büyük bir disk kullan.",
  disk_sector:
    "Disk yedektekinden farklı yapıda, sektörlerinin boyutu başka. Başka bir disk kullan. Yedekte sektör boyutu belirtilmemişse de aynı durum olur.",
  disk_changed:
    "Disk bu sırada değişti ya da kullanıldı. Onu kullanan programları kapat ve yeniden dene.",
  disk_replaced: "Diskteki bölüm tablosu öncekinden farklı. Doğru disk olduğunu kontrol et.",
  disk_volume_live: "Bu sürücü kullanılırken okundu. O sırada açık olan dosyalar eksik olabilir.",
  "detail.volume": "Sürücü: {detail}",
};
