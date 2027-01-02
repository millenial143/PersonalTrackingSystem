import tempfile
import unittest
from pathlib import Path
from check_docker_storage import compare, under


class ComparisonTests(unittest.TestCase):
    def test_equal_changed_missing_and_link(self):
        with tempfile.TemporaryDirectory() as d:
            a, b = Path(d)/'a', Path(d)/'b'
            a.mkdir(); b.mkdir()
            for p in (a, b):
                (p/'same').write_text('same')
                (p/'link').symlink_to('/nonexistent')
            (a/'changed').write_text('a'); (b/'changed').write_text('b')
            (a/'missing').write_text('x')
            counts, _ = compare(a, b)
            self.assertEqual(counts['разное содержимое'], 1)
            self.assertEqual(counts['нет на HDD'], 1)
            self.assertEqual(counts['проверено файлов'], 2)

    def test_target_symlink_not_traversed_and_mount_skipped(self):
        with tempfile.TemporaryDirectory() as d:
            a, b = Path(d)/'a', Path(d)/'b'
            a.mkdir(); b.mkdir()
            (a/'dir').mkdir(); (b/'dir').symlink_to(a/'dir')
            (a/'mount').mkdir(); (b/'mount').mkdir()
            (a/'file').write_text('same'); (b/'file').write_text('same')
            counts, _ = compare(a, b, {str(b), str(a/'mount')})
            self.assertEqual(counts['проверено файлов'], 1)
            self.assertEqual(counts['разный тип'], 1)
            self.assertEqual(counts['вложенное монтирование, пропущено'], 1)

    def test_path_boundary(self):
        self.assertTrue(under('/old/a', Path('/old')))
        self.assertFalse(under('/old-other/a', Path('/old')))


if __name__ == '__main__':
    unittest.main()
