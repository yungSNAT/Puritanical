document.querySelectorAll('.menu').forEach((menu) => {
  const submenu = menu.querySelector('.submenu');
  const show = () => {
    submenu.style.display = 'block';
  };
  const hide = () => {
    submenu.style.display = 'none';
  };
  hide();
  menu.addEventListener('mouseenter', show);
  menu.addEventListener('mouseleave', hide);
  menu.addEventListener('focusin', show);
  menu.addEventListener('focusout', hide);
});
